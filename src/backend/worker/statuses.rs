//! The worker side of the account status ("story") updates.
//!
//! Incoming posts are filed in the archive `statuses` table, with their own
//! protobuf so their media can be downloaded again. Pictures download into
//! the media cache on arrival, like any attachment; a video once the viewer
//! shows its post. Outgoing posts go through the
//! protocol library status API, to the audience the phone's privacy setting
//! names, and never to a wider one.

use super::*;

use crate::model::{STATUS_LIFE_SECS, StatusUpdate};

/// Why a status has nobody to go to.
#[derive(Debug, PartialEq, Eq)]
enum NoAudience {
    /// The audience resolves to nobody, or its mode is unknown.
    Nobody,
    /// The deny list names a privacy id whose number this account does not
    /// know, so the saved contact it is cannot be left out.
    Unmatched,
}

/// What a status post downloads: its picture or its video.
enum StatusMedia {
    Image(wa::message::ImageMessage),
    Video(wa::message::VideoMessage),
}

impl StatusMedia {
    /// The post's picture or video, if it has one. A round video (PTV) is a
    /// video too, as the worker classifies it.
    fn of(base: &wa::Message) -> Option<Self> {
        if let Some(image) = base.image_message.as_option() {
            Some(Self::Image(image.clone()))
        } else {
            base.video_message
                .as_option()
                .or(base.ptv_message.as_option())
                .map(|video| Self::Video(video.clone()))
        }
    }

    fn downloadable(&self) -> &dyn Downloadable {
        match self {
            Self::Image(image) => image,
            Self::Video(video) => video,
        }
    }

    fn mime(&self) -> String {
        match self {
            Self::Image(image) => image.mimetype.clone(),
            Self::Video(video) => video.mimetype.clone(),
        }
        .unwrap_or_default()
    }

    /// A picture downloads on its own, under the automatic limit; a video
    /// only once the person opens the post, like a clip clicked in a chat.
    fn limit(&self) -> u64 {
        match self {
            Self::Image(_) => ATTACHMENT_DOWNLOAD_LIMIT,
            Self::Video(_) => u64::MAX,
        }
    }
}

/// The people a status goes to for one known audience mode: a restricted
/// audience that names no member is never widened to everyone. `canonical`
/// names a person as this account files them, so a privacy id and a phone
/// number compare equal.
fn status_audience(
    mode: wa::sync_action_value::status_privacy_action::StatusDistributionMode,
    saved: &[Jid],
    allowed: &[Jid],
    selected: &[Jid],
    canonical: impl Fn(&Jid) -> String,
) -> Result<Vec<Jid>, NoAudience> {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let mut recipients = match mode {
        Mode::CONTACTS => saved.to_vec(),
        Mode::ALLOW_LIST => allowed.to_vec(),
        Mode::DENY_LIST => {
            if allowed
                .iter()
                .any(|jid| jid.is_lid() && canonical(jid).ends_with("@lid"))
            {
                return Err(NoAudience::Unmatched);
            }
            let excluded: Vec<String> = allowed.iter().map(&canonical).collect();
            saved
                .iter()
                .filter(|jid| !excluded.contains(&canonical(jid)))
                .cloned()
                .collect()
        }
        Mode::CLOSE_FRIENDS | Mode::CUSTOM_LIST => selected.to_vec(),
        _ => return Err(NoAudience::Nobody),
    };
    recipients.sort_by_key(|jid| canonical(jid));
    recipients.dedup_by(|left, right| canonical(left) == canonical(right));
    if recipients.is_empty() {
        Err(NoAudience::Nobody)
    } else {
        Ok(recipients)
    }
}

impl Worker {
    /// Reads the live statuses from the archive and hands them to the
    /// Updates page. Statuses older than their 24 hours are forgotten first.
    pub(super) fn emit_statuses(&mut self) {
        let before = crate::util::now() - STATUS_LIFE_SECS;
        if let Err(error) = self.archive.prune_statuses(before) {
            log::warn!("could not prune old statuses: {error}");
        }
        let statuses = self.archive.statuses().unwrap_or_default();
        self.emit(Event::Statuses(statuses));
        self.emit_status_views();
    }

    /// Emits all recorded viewers (with repeat view counts and delivery info) for our statuses.
    pub(super) fn emit_status_views(&self) {
        let rows = match self.archive.status_views() {
            Ok(rows) => rows,
            Err(error) => {
                log::warn!("could not load status views: {error}");
                return;
            }
        };
        let mut resolved = std::collections::HashMap::with_capacity(rows.len());
        for (status_id, viewers) in rows {
            let mapped = viewers
                .into_iter()
                .map(|row| {
                    let canonical = self.canonical_str(&row.viewer);
                    let name = self.name_for(&canonical).unwrap_or_else(|| {
                        canonical.split('@').next().unwrap_or(&canonical).to_owned()
                    });
                    crate::model::StatusViewer {
                        id: canonical,
                        name,
                        view_count: row.view_count,
                        last_viewed_at: row.last_viewed_at,
                        delivered_at: row.delivered_at,
                    }
                })
                .collect();
            resolved.insert(status_id, mapped);
        }
        self.emit(Event::StatusViews(resolved));
    }

    /// Files one incoming (or phone-sent) status post.
    pub(super) fn ingest_status(&mut self, message: &Arc<wa::Message>, info: &MessageInfo) {
        let sender = if info.source.is_from_me {
            self.me()
        } else {
            self.canonical(&info.source.sender)
        };
        let from_me = info.source.is_from_me || self.is_me(&sender);
        let base = message.get_base_message();
        // A revoke takes the post back; a reaction is not part of the feed.
        if let Some(protocol) = base.protocol_message.as_option() {
            if protocol.r#type == Some(wa::message::protocol_message::Type::REVOKE)
                && let Some(target) = protocol.key.as_option().and_then(|key| key.id.clone())
            {
                let _ = self.archive.remove_status(&target);
                self.emit_statuses();
            }
            return;
        }
        if let Some(reaction) = base.reaction_message.as_option() {
            if let Some(target_id) = reaction.key.as_option().and_then(|key| key.id.clone()) {
                let emoji = reaction.text.clone().unwrap_or_default();
                if from_me {
                    self.emit(Event::StatusReacted {
                        id: target_id,
                        emoji,
                    });
                } else {
                    let sender_name = (!info.push_name.is_empty())
                        .then(|| info.push_name.to_string())
                        .or_else(|| self.name_for(&sender));
                    self.emit(Event::StatusReactionReceived {
                        id: target_id,
                        sender,
                        sender_name,
                        emoji,
                    });
                }
            }
            return;
        }
        if let Some(enc) = base.enc_reaction_message.as_option() {
            if let (Some(target_id), Some(payload), Some(iv)) = (
                enc.target_message_key
                    .as_option()
                    .and_then(|k| k.id.as_deref()),
                enc.enc_payload.as_deref(),
                enc.enc_iv.as_deref(),
            ) && let Some(raw_parent) = self.archive.status_raw(target_id).ok().flatten()
                && let Ok(parent_msg) = wa::Message::decode_from_slice(&raw_parent)
                && let Some(secret) = parent_msg
                    .message_context_info
                    .as_option()
                    .and_then(|m| m.message_secret.as_deref())
            {
                let parent_author = self
                    .archive
                    .status(target_id)
                    .ok()
                    .flatten()
                    .map(|s| s.sender)
                    .unwrap_or_else(|| self.me());
                let reactor = info.source.sender.to_non_ad_string();
                let mut candidates = vec![(parent_author.clone(), reactor.clone())];
                if let Some(p_jid) = Self::jid_of(&parent_author)
                    && let Some(alt_p) = self.alt_jid(&p_jid)
                {
                    candidates.push((alt_p.to_non_ad_string(), reactor.clone()));
                }
                if let Some(alt_r) = self.alt_jid(&info.source.sender) {
                    let alt_r = alt_r.to_non_ad_string();
                    candidates.push((parent_author.clone(), alt_r.clone()));
                    if let Some(p_jid) = Self::jid_of(&parent_author)
                        && let Some(alt_p) = self.alt_jid(&p_jid)
                    {
                        candidates.push((alt_p.to_non_ad_string(), alt_r));
                    }
                }
                for (creator, who) in candidates {
                    if let Ok(decrypted) =
                        whatsapp_rust::wacore::reaction::decrypt_reaction_with_secret(
                            payload, iv, secret, target_id, &creator, &who,
                        )
                    {
                        let emoji = decrypted.text.unwrap_or_default();
                        if from_me {
                            self.emit(Event::StatusReacted {
                                id: target_id.to_owned(),
                                emoji,
                            });
                        } else {
                            let sender_name = (!info.push_name.is_empty())
                                .then(|| info.push_name.to_string())
                                .or_else(|| self.name_for(&sender));
                            self.emit(Event::StatusReactionReceived {
                                id: target_id.to_owned(),
                                sender,
                                sender_name,
                                emoji,
                            });
                        }
                        break;
                    }
                }
            }
            return;
        }
        let background = base
            .extended_text_message
            .as_option()
            .and_then(|text| text.background_argb);
        let Some(content) = classify(message) else {
            return;
        };
        // The feed shows text, pictures and clips; anything else WhatsApp
        // adds later is kept as its user-facing description.
        let content = match content {
            Content::Text { text, .. } => Content::Text {
                text,
                preview: None,
            },
            other => other,
        };
        // The picture already in the archive stays, however this copy came.
        let already_downloaded = self
            .archive
            .status(&info.id)
            .ok()
            .flatten()
            .and_then(|stored| stored.content.media().and_then(|media| media.path.clone()))
            .is_some();
        let sender_name = (!info.push_name.is_empty())
            .then(|| info.push_name.to_string())
            .or_else(|| self.name_for(&sender));
        let status = StatusUpdate {
            id: info.id.to_string(),
            sender: sender.clone(),
            sender_name,
            timestamp: info.timestamp.as_secs(),
            from_me,
            content,
            background,
            viewed: from_me,
            download_failed: false,
        };
        if let Err(error) = self.archive.put_status(&status) {
            log::warn!("could not store a status update: {error}");
            return;
        }
        if let Err(error) = self
            .archive
            .set_status_raw(&status.id, &message.encode_to_vec())
        {
            log::warn!("could not store a status update's raw message: {error}");
        }
        // A status picture downloads like any attachment, into the cache. A
        // video waits until the viewer reaches it: clips are larger, and most
        // are never opened.
        if !already_downloaded && let Some(image) = base.image_message.as_option() {
            self.download_status_media(&status.id, &sender, StatusMedia::Image(image.clone()));
        }
        self.emit_statuses();
    }

    /// Downloads a status picture or video into the media cache, once at a
    /// time per status.
    fn download_status_media(&mut self, id: &str, sender: &str, media: StatusMedia) {
        if !self.status_downloads.insert(id.to_owned()) {
            return;
        }
        let Some(client) = self.client.clone() else {
            // Offline: the viewer offers Try again, as for a failed download.
            self.status_downloads.remove(id);
            let _ = self.archive.set_status_download_failed(id, true);
            self.emit_statuses();
            return;
        };
        let dir = self.dirs.media_cache_dir();
        let commands = self.commands.clone();
        let id = id.to_owned();
        let sender = sender.to_owned();
        let session = self.account_session;
        tokio::spawn(async move {
            let path = media_path(&dir, &sender, &id, &media.mime(), None);
            let result = with_attachment_deadline(
                attachment_deadline(media.downloadable().file_length()),
                download_attachment(&client, media.downloadable(), &dir, &path, media.limit()),
            )
            .await;
            let _ = commands.send(Command::StatusDownloaded {
                session,
                id,
                result,
            });
        });
    }

    /// Downloads a status's picture or video from the post's stored
    /// protobuf: a video once the viewer shows it, and either one again after
    /// a failed download or one the media cache has lost.
    pub(super) fn fetch_status_media(&mut self, id: String) {
        let Some(status) = self.archive.status(&id).ok().flatten() else {
            return;
        };
        let media = self
            .archive
            .status_raw(&id)
            .ok()
            .flatten()
            .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
            .and_then(|message| StatusMedia::of(message.get_base_message()));
        let Some(media) = media else {
            // A post whose media cannot be read now offers Try again rather
            // than waiting on a download that never started.
            let _ = self.archive.set_status_download_failed(&id, true);
            self.emit_statuses();
            return;
        };
        let sender = status.sender.clone();
        self.download_status_media(&id, &sender, media);
    }

    /// Files a downloaded status picture or video, or records that it failed.
    pub(super) fn status_downloaded(&mut self, id: String, result: Result<PathBuf, String>) {
        self.status_downloads.remove(&id);
        match result {
            Ok(path) => {
                // A file the archive does not name is not downloaded: the viewer
                // would wait on it forever, so it offers Try again instead.
                let filed = self.archive.set_status_media_path(&id, &path).is_ok();
                let _ = self.archive.set_status_download_failed(&id, !filed);
            }
            Err(error) => {
                log::debug!("status media not downloaded: {error}");
                let _ = self.archive.set_status_download_failed(&id, true);
            }
        }
        self.emit_statuses();
    }

    /// The saved contacts a status goes to, from the phone's audience
    /// setting, and the privacy setting that names that audience. A
    /// restricted audience that resolves to nobody is an error, never a
    /// reason to send to everyone.
    fn status_recipients(
        &self,
        client: &Client,
    ) -> Result<(Vec<Jid>, whatsapp_rust::StatusPrivacySetting), String> {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        use whatsapp_rust::StatusPrivacySetting;
        let locale = self.locale;
        let unsynced = || {
            crate::i18n::gettext(
                locale,
                "Your status audience has not reached this device yet",
            )
            .into_owned()
        };
        let none =
            || crate::i18n::gettext(locale, "No contacts to share the status with").into_owned();
        let Some(audience) = client.status().audience() else {
            return Err(unsynced());
        };
        // An unknown mode is not permission to use everyone.
        let Some(mode) = audience.mode.and_then(|mode| mode.as_known()) else {
            return Err(unsynced());
        };
        let user = |id: &str| {
            id.parse::<Jid>()
                .ok()
                .filter(|jid| jid.is_pn() || jid.is_lid())
        };
        let listed = |ids: &[String]| ids.iter().filter_map(|id| user(id)).collect::<Vec<_>>();
        let saved: Vec<Jid> = self
            .contacts
            .values()
            .filter(|contact| contact.saved)
            .filter_map(|contact| user(&contact.id))
            .collect();
        let selected = |lists: &[wa::sync_action_value::status_privacy_action::CustomList]| {
            lists
                .iter()
                .filter(|list| list.is_selected == Some(true))
                .flat_map(|list| listed(&list.user_jid))
                .collect::<Vec<_>>()
        };
        let recipients = status_audience(
            mode,
            &saved,
            &listed(&audience.user_jid),
            &selected(&audience.custom_lists),
            |jid| self.canonical(jid),
        )
        .map_err(|reason| match reason {
            NoAudience::Nobody => none(),
            // A person the phone excludes by privacy id could still receive
            // the post, so it waits until their number is known.
            NoAudience::Unmatched => crate::i18n::gettext(
                locale,
                "Your status audience names someone this device does not know yet",
            )
            .into_owned(),
        })?;
        let privacy = match mode {
            Mode::CONTACTS => StatusPrivacySetting::Contacts,
            Mode::DENY_LIST => StatusPrivacySetting::DenyList,
            _ => StatusPrivacySetting::AllowList,
        };
        Ok((recipients, privacy))
    }

    /// Resolves status recipients for an explicit user-selected audience override,
    /// or delegates to the phone's synced privacy setting for `PhoneDefault`.
    fn status_recipients_for(
        &self,
        client: &Client,
        audience: &crate::settings::StatusAudience,
    ) -> Result<(Vec<Jid>, whatsapp_rust::StatusPrivacySetting), String> {
        use crate::settings::StatusAudience;
        use whatsapp_rust::StatusPrivacySetting;
        if matches!(audience, StatusAudience::PhoneDefault) {
            return self.status_recipients(client);
        }
        let user = |id: &str| {
            id.parse::<Jid>()
                .ok()
                .filter(|jid| jid.is_pn() || jid.is_lid())
        };
        let mut saved: Vec<Jid> = self
            .contacts
            .values()
            .filter(|contact| contact.saved)
            .filter_map(|contact| user(&contact.id))
            .collect();
        if saved.is_empty() {
            saved = self
                .contacts
                .values()
                .filter_map(|contact| user(&contact.id))
                .collect();
        }
        let (mut recipients, privacy) = match audience {
            StatusAudience::PhoneDefault => unreachable!(),
            StatusAudience::AllContacts => (saved, StatusPrivacySetting::Contacts),
            StatusAudience::Except { excluded } => {
                let excluded_keys: Vec<String> =
                    excluded.iter().map(|id| self.canonical_str(id)).collect();
                let filtered = saved
                    .into_iter()
                    .filter(|jid| !excluded_keys.contains(&self.canonical(jid)))
                    .collect();
                (filtered, StatusPrivacySetting::DenyList)
            }
            StatusAudience::Only { included } => {
                let picked: Vec<Jid> = included.iter().filter_map(|id| user(id)).collect();
                (picked, StatusPrivacySetting::AllowList)
            }
        };
        recipients.sort_by_key(|jid| self.canonical(jid));
        recipients.dedup_by(|left, right| self.canonical(left) == self.canonical(right));
        if recipients.is_empty() {
            return Err(crate::i18n::gettext(
                self.locale,
                "No contacts selected to share the status with",
            )
            .into_owned());
        }
        Ok((recipients, privacy))
    }

    /// The client and audience for a post, or the post's failure told to
    /// the window.
    fn status_send_target(
        &mut self,
        attempt: u64,
        audience: &crate::settings::StatusAudience,
    ) -> Option<(Arc<Client>, Vec<Jid>, whatsapp_rust::StatusPrivacySetting)> {
        let target = match self.client.clone() {
            Some(client) => self
                .status_recipients_for(&client, audience)
                .map(|(recipients, privacy)| (client, recipients, privacy)),
            None => {
                Err(crate::i18n::gettext(self.locale, "Not connected to WhatsApp").into_owned())
            }
        };
        match target {
            Ok(target) => Some(target),
            Err(error) => {
                self.emit(Event::StatusFailed { attempt, error });
                None
            }
        }
    }

    pub(super) fn send_status_text(
        &mut self,
        attempt: u64,
        text: String,
        background: u32,
        audience: crate::settings::StatusAudience,
    ) {
        let Some((client, recipients, privacy)) = self.status_send_target(attempt, &audience)
        else {
            return;
        };
        let options = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy);
        let session = self.account_session;
        let commands = self.commands.clone();
        let text_for_file = text.clone();
        tokio::spawn(async move {
            let first = client
                .status()
                .send_text(
                    &text,
                    background,
                    wa::message::extended_text_message::FontType::SYSTEM,
                    &recipients,
                    options.clone(),
                )
                .await;
            let result = match first {
                Ok(sent) => Ok(sent),
                Err(first_error) => {
                    log::warn!(
                        "status text send failed, retrying with refreshed devices: {first_error}"
                    );
                    client
                        .status()
                        .send_text(
                            &text,
                            background,
                            wa::message::extended_text_message::FontType::SYSTEM,
                            &recipients,
                            options.with_device_freshness(whatsapp_rust::Freshness::Refresh),
                        )
                        .await
                }
            };
            let command = match result {
                Ok(sent) => Command::StatusPosted {
                    session,
                    attempt,
                    id: sent.message_id.to_string(),
                    content: Content::Text {
                        text: text_for_file,
                        preview: None,
                    },
                    background: Some(background),
                },
                Err(error) => {
                    log::warn!("status text post failed: {error}");
                    Command::StatusFailed {
                        session,
                        attempt,
                        error: error.to_string(),
                    }
                }
            };
            let _ = commands.send(command);
        });
    }

    pub(super) fn send_status_image(
        &mut self,
        attempt: u64,
        path: PathBuf,
        caption: Option<String>,
        audience: crate::settings::StatusAudience,
    ) {
        let Some((client, recipients, privacy)) = self.status_send_target(attempt, &audience)
        else {
            return;
        };
        let options = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy);
        let session = self.account_session;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let send = async {
                let data = tokio::fs::read(&path)
                    .await
                    .map_err(|error| error.to_string())?;
                let picture = image::load_from_memory(&data).map_err(|error| error.to_string())?;
                let thumbnail = encode_jpeg(&picture.thumbnail(320, 320), 70)?;
                // The wire declares image/jpeg, so the upload is a JPEG
                // whatever the picked file was.
                let jpeg = encode_jpeg(&picture, 90)?;
                let (width, height) = (picture.width(), picture.height());
                let upload = client
                    .upload(jpeg, MediaType::Image, UploadOptions::default())
                    .await
                    .map_err(|error| error.to_string())?;
                let first = client
                    .status()
                    .send_image(
                        upload.clone(),
                        thumbnail.clone(),
                        caption.as_deref(),
                        &recipients,
                        options.clone(),
                    )
                    .await;
                let sent = match first {
                    Ok(sent) => sent,
                    Err(first_error) => {
                        log::warn!("status image send failed, retrying with refreshed devices: {first_error}");
                        client
                            .status()
                            .send_image(
                                upload,
                                thumbnail,
                                caption.as_deref(),
                                &recipients,
                                options.with_device_freshness(whatsapp_rust::Freshness::Refresh),
                            )
                            .await
                            .map_err(|error| {
                                log::warn!("status image post failed: {error}");
                                error.to_string()
                            })?
                    }
                };
                Ok::<_, String>((sent, width, height))
            }
            .await;
            let command = match send {
                Ok((sent, width, height)) => {
                    let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                    Command::StatusPosted {
                        session,
                        attempt,
                        id: sent.message_id.to_string(),
                        content: Content::Image {
                            caption,
                            media: Media {
                                mime: "image/jpeg".to_owned(),
                                size,
                                width: Some(width),
                                height: Some(height),
                                album: None,
                                path: Some(path),
                                state: Default::default(),
                            },
                            motion: None,
                        },
                        background: None,
                    }
                }
                Err(error) => Command::StatusFailed {
                    session,
                    attempt,
                    error,
                },
            };
            let _ = commands.send(command);
        });
    }

    pub(super) fn send_status_video(
        &mut self,
        attempt: u64,
        path: PathBuf,
        duration: Option<u32>,
        caption: Option<String>,
        audience: crate::settings::StatusAudience,
    ) {
        let Some((client, recipients, privacy)) = self.status_send_target(attempt, &audience)
        else {
            return;
        };
        let options = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy);
        let session = self.account_session;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let send = async {
                let data = tokio::fs::read(&path)
                    .await
                    .map_err(|error| error.to_string())?;
                let size = data.len() as u64;
                let poster = {
                    let bytes = data.clone();
                    tokio::task::spawn_blocking(move || crate::animation::poster(&bytes))
                        .await
                        .ok()
                        .flatten()
                };
                let thumbnail = poster
                    .as_ref()
                    .and_then(|poster| poster.picture.clone())
                    .and_then(|picture| thumbnail_jpeg(&image::DynamicImage::ImageRgb8(picture)))
                    .or_else(|| {
                        encode_jpeg(&image::DynamicImage::new_rgb8(16, 16), 70).ok()
                    })
                    .unwrap_or_default();
                let width = poster.as_ref().map(|poster| poster.width);
                let height = poster.as_ref().map(|poster| poster.height);
                let seconds = duration
                    .filter(|secs| *secs > 0)
                    .or_else(|| poster.as_ref().map(|poster| poster.seconds))
                    .unwrap_or(0);
                let upload = client
                    .upload(data, MediaType::Video, UploadOptions::default())
                    .await
                    .map_err(|error| error.to_string())?;
                let first = client
                    .status()
                    .send_video(
                        upload.clone(),
                        thumbnail.clone(),
                        seconds,
                        caption.as_deref(),
                        &recipients,
                        options.clone(),
                    )
                    .await;
                let sent = match first {
                    Ok(sent) => sent,
                    Err(first_error) => {
                        log::warn!(
                            "status video send failed, retrying with refreshed devices: {first_error}"
                        );
                        client
                            .status()
                            .send_video(
                                upload,
                                thumbnail,
                                seconds,
                                caption.as_deref(),
                                &recipients,
                                options.with_device_freshness(whatsapp_rust::Freshness::Refresh),
                            )
                            .await
                            .map_err(|error| {
                                log::warn!("status video post failed: {error}");
                                error.to_string()
                            })?
                    }
                };
                Ok::<_, String>((sent, size, width, height, seconds))
            }
            .await;
            let command = match send {
                Ok((sent, size, width, height, seconds)) => Command::StatusPosted {
                    session,
                    attempt,
                    id: sent.message_id.to_string(),
                    content: Content::Video {
                        caption,
                        media: Media {
                            mime: "video/mp4".to_owned(),
                            size,
                            width,
                            height,
                            album: None,
                            path: Some(path),
                            state: Default::default(),
                        },
                        seconds: (seconds > 0).then_some(seconds),
                        gif: false,
                        note: false,
                    },
                    background: None,
                },
                Err(error) => Command::StatusFailed {
                    session,
                    attempt,
                    error,
                },
            };
            let _ = commands.send(command);
        });
    }

    /// Files a status we posted, so it shows among our own updates.
    pub(super) fn status_posted(
        &mut self,
        attempt: u64,
        id: String,
        content: Content,
        background: Option<u32>,
    ) {
        let status = StatusUpdate {
            id,
            sender: self.me(),
            sender_name: self.me_name.clone(),
            timestamp: crate::util::now(),
            from_me: true,
            content,
            background,
            viewed: true,
            download_failed: false,
        };
        if let Err(error) = self.archive.put_status(&status) {
            log::warn!("could not store our status update: {error}");
        }
        self.emit(Event::StatusPosted { attempt });
        self.emit_statuses();
    }

    /// Marks one status viewed here and, when read receipts are on and the
    /// account privacy allows them, tells WhatsApp so its poster sees it.
    pub(super) fn mark_status_viewed(&mut self, id: String, sender: String, receipts: bool) {
        let _ = self.archive.mark_status_viewed(&id);
        if let (Some(client), Ok(jid)) = (self.client.clone(), sender.parse::<Jid>()) {
            let commands = self.commands.clone();
            tokio::spawn(async move {
                let status = Jid::status_broadcast();
                if !receipts || !receipt_allowed(&client, &status, &commands, true).await {
                    return;
                }
                let ids = [id.as_str()];
                if let Err(error) = client.mark_as_read(&status, Some(&jid), &ids).await {
                    log::debug!("status read receipt not sent: {error}");
                }
            });
        }
        self.emit_statuses();
    }

    /// Replies directly to a contact's status update as a quoted DM to its author.
    pub(super) fn reply_status(&mut self, id: String, sender: ChatId, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let (Some(client), Some(sender_jid)) = (self.connected_client(), Self::jid_of(&sender))
        else {
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "Not connected to WhatsApp").into_owned(),
            ));
            return;
        };
        let status = self.archive.status(&id).ok().flatten();
        let summary = status
            .as_ref()
            .map(|row| row.content.summary())
            .unwrap_or_else(|| crate::i18n::gettext(self.locale, "Status").into_owned());
        let labelled = status.as_ref().map(|row| row.content.labelled());
        let sender_name = status
            .as_ref()
            .and_then(|row| row.sender_name.clone())
            .or_else(|| self.name_for(&sender));
        let quoted_body = self
            .archive
            .status_raw(&id)
            .ok()
            .flatten()
            .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
            .unwrap_or_else(|| wa::Message::text(summary.clone()));
        let status_jid = Jid::status_broadcast();
        let mut context = whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info(
            id.clone(),
            &sender_jid,
            &status_jid,
            &sender_jid,
            &quoted_body,
        );
        silence_everyone(&mut context);
        let (mut message, content, thumbnail) = self.compose_text(text, Some(context), &[], None);
        let expiration = self.apply_ephemeral(&sender, &mut message);
        let msg_id = client.generate_message_id().into_string();
        let chat_name = sender_name.clone().unwrap_or_else(|| sender.clone());
        let _ = self.archive.ensure_chat(&sender, &chat_name);
        let shown = Quoted {
            chat: Some(status_jid.to_string()),
            id: id.clone(),
            sender: sender.clone(),
            sender_name,
            summary,
            labelled,
            mentions: Vec::new(),
        };
        let row = Message {
            id: msg_id.clone(),
            chat: sender.clone(),
            sender: self.me(),
            sender_name: None,
            from_me: true,
            timestamp: crate::util::now(),
            content,
            status: Delivery::Pending,
            delivered_at: None,
            read_at: None,
            quoted: Some(shown),
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail,
        };
        self.store_message(row, Some(message.encode_to_vec()), None);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            sender.clone(),
            sender_jid,
            msg_id,
            message,
            expiration,
            None,
        ));
        self.emit(Event::StatusReplied { id, sender });
    }

    /// Sends or clears an official WhatsApp Status Like (`💚`) on a contact's status update.
    ///
    /// Dispatches through `client.status().send_raw(...)` on `status@broadcast` (with
    /// `[author_jid]` recipients so both the poster's phone and our own phone receive the
    /// status reaction cleanly under LID addressing), with a fallback to `send_reaction_raw`.
    pub(super) fn react_status(&mut self, id: String, sender: ChatId, emoji: String) {
        let (Some(client), Some(sender_jid)) = (self.connected_client(), Self::jid_of(&sender))
        else {
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "Not connected to WhatsApp").into_owned(),
            ));
            return;
        };
        // Prefer the poster's LID in key.participant because post-LID-migration status
        // updates on status@broadcast are addressed by LID.
        let participant_jid = if sender_jid.is_pn() {
            self.alt_jid(&sender_jid)
                .unwrap_or_else(|| sender_jid.clone())
        } else {
            sender_jid.clone()
        };
        let status_jid = Jid::status_broadcast();
        let key = {
            let mut proto = wa::MessageKey::default();
            proto.remote_jid = Some(status_jid.to_string());
            proto.from_me = Some(false);
            proto.id = Some(id.clone());
            proto.participant = Some(participant_jid.to_non_ad_string());
            proto
        };
        let sent_emoji = emoji.clone();
        let reaction_msg = whatsapp_rust::wacore::proto_helpers::build_reaction_message(
            key.clone(),
            &sent_emoji,
            crate::util::now() * 1000,
        );
        tokio::spawn(async move {
            let recipients = [sender_jid.clone()];
            let options = whatsapp_rust::StatusSendOptions::default();
            let first = client
                .status()
                .send_raw(reaction_msg.clone(), &recipients, options.clone())
                .await;
            let result = match first {
                Ok(ok) => Ok(ok),
                Err(first_err) => {
                    log::debug!(
                        "status reaction send_raw failed, retrying with refreshed devices: {first_err}"
                    );
                    match client
                        .status()
                        .send_raw(
                            reaction_msg,
                            &recipients,
                            options.with_device_freshness(whatsapp_rust::Freshness::Refresh),
                        )
                        .await
                    {
                        Ok(ok) => Ok(ok),
                        Err(second_err) => {
                            log::debug!(
                                "status reaction send_raw retry failed ({second_err}), falling back to send_reaction_raw"
                            );
                            client.send_reaction_raw(status_jid, key, &sent_emoji).await
                        }
                    }
                }
            };
            if let Err(error) = result {
                log::warn!("could not send a status reaction: {error}");
            }
        });
        self.emit(Event::StatusReacted { id, emoji });
    }

    /// Picks a picture or video for a status post with the desktop picker.
    pub(super) fn pick_status_image(&self, token: u64) {
        let events = self.events.clone();
        let waker = self.waker.clone();
        let locale = self.locale;
        tokio::task::spawn_blocking(move || {
            let path = rfd::FileDialog::new()
                .set_title(crate::i18n::gettext(
                    locale,
                    "Choose a photo or video for your status",
                ))
                .add_filter(
                    crate::i18n::gettext(locale, "Photos and videos"),
                    &[
                        "jpg", "jpeg", "png", "webp", "gif", "mp4", "mov", "mkv", "webm", "m4v",
                    ],
                )
                .pick_file();
            let _ = events.send(Event::StatusImagePicked { token, path });
            waker.wake();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A post's picture downloads under the automatic limit and its video
    /// as one the person asked for; a text post has nothing to download.
    #[test]
    fn a_status_downloads_its_picture_or_video() {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        let mut picture = wa::Message::default();
        picture.image_message = MessageField::some(image);
        let media = StatusMedia::of(&picture).expect("a picture");
        assert_eq!(media.mime(), "image/jpeg");
        assert_eq!(media.limit(), ATTACHMENT_DOWNLOAD_LIMIT);

        let mut clip = wa::message::VideoMessage::default();
        clip.mimetype = Some("video/mp4".into());
        let mut video = wa::Message::default();
        video.video_message = MessageField::some(clip);
        let media = StatusMedia::of(&video).expect("a video");
        assert_eq!(media.mime(), "video/mp4");
        assert_eq!(media.limit(), u64::MAX);

        // A round video is classified as a video, so it downloads as one.
        let mut round = wa::message::VideoMessage::default();
        round.mimetype = Some("video/mp4".into());
        let mut note = wa::Message::default();
        note.ptv_message = MessageField::some(round);
        let media = StatusMedia::of(&note).expect("a round video");
        assert!(matches!(media, StatusMedia::Video(_)));

        assert!(StatusMedia::of(&wa::Message::default()).is_none());
    }

    /// A post whose stored protobuf cannot be read offers Try again, instead
    /// of leaving the viewer on a download that never started.
    #[test]
    fn a_status_whose_media_cannot_be_read_offers_try_again() {
        let (mut worker, events, _commands, _wa) = super::super::receipt_tests::worker();
        let status = StatusUpdate {
            id: "status-video".into(),
            sender: "1@s.whatsapp.net".into(),
            sender_name: None,
            timestamp: crate::util::now(),
            from_me: false,
            content: crate::model::Content::Video {
                caption: None,
                media: crate::model::Media {
                    mime: "video/mp4".into(),
                    size: 10,
                    width: None,
                    height: None,
                    album: None,
                    path: None,
                    state: Default::default(),
                },
                seconds: Some(4),
                gif: false,
                note: false,
            },
            background: None,
            viewed: false,
            download_failed: false,
        };
        // Filed without its protobuf, so there is nothing to download from.
        worker.archive.put_status(&status).expect("stored");
        worker.fetch_status_media("status-video".into());
        let stored = worker
            .archive
            .status("status-video")
            .expect("read")
            .expect("there");
        assert!(stored.download_failed, "the viewer offers Try again");
        let told = events.try_iter().any(|event| {
            matches!(&event, Event::Statuses(statuses)
                if statuses.iter().any(|status| status.id == "status-video" && status.download_failed))
        });
        assert!(told, "the window hears it");
        assert!(worker.status_downloads.is_empty(), "nothing is in flight");
    }

    fn jid(id: &str) -> Jid {
        id.parse().expect("a jid")
    }

    #[test]
    fn a_restricted_audience_never_widens_to_everyone() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [
            jid("15550000001@s.whatsapp.net"),
            jid("15550000002@s.whatsapp.net"),
        ];
        let same = |jid: &Jid| jid.user.to_string();
        // A restricted list that selects nobody is nobody, not everyone.
        for mode in [Mode::CLOSE_FRIENDS, Mode::CUSTOM_LIST] {
            assert_eq!(
                status_audience(mode, &saved, &[], &[], same),
                Err(NoAudience::Nobody)
            );
        }
        // An allow list with no entry is nobody either.
        assert_eq!(
            status_audience(Mode::ALLOW_LIST, &saved, &[], &[], same),
            Err(NoAudience::Nobody)
        );
        // Contacts with nothing saved is nobody.
        assert_eq!(
            status_audience(Mode::CONTACTS, &[], &[], &[], same),
            Err(NoAudience::Nobody)
        );
        // A selected list keeps exactly its members.
        let selected = [jid("15550000003@s.whatsapp.net")];
        assert_eq!(
            status_audience(Mode::CUSTOM_LIST, &saved, &[], &selected, same).unwrap(),
            selected
        );
    }

    #[test]
    fn a_deny_list_excludes_by_canonical_identity() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [
            jid("15550000001@s.whatsapp.net"),
            jid("15550000002@s.whatsapp.net"),
        ];
        // The excluded entry is the privacy id of the second saved contact.
        let excluded = [jid("42@lid")];
        let canonical = |jid: &Jid| match jid.user.as_str() {
            "42" => "15550000002".to_owned(),
            user => user.to_owned(),
        };
        let recipients =
            status_audience(Mode::DENY_LIST, &saved, &excluded, &[], canonical).unwrap();
        assert_eq!(recipients, [jid("15550000001@s.whatsapp.net")]);
    }

    /// A deny list naming a privacy id with no known number refuses the
    /// post: the saved contact it is could otherwise receive it.
    #[test]
    fn a_deny_list_with_an_unknown_privacy_id_refuses() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [jid("15550000002@s.whatsapp.net")];
        let excluded = [jid("42@lid")];
        let unmapped = |jid: &Jid| jid.to_string();
        assert_eq!(
            status_audience(Mode::DENY_LIST, &saved, &excluded, &[], unmapped),
            Err(NoAudience::Unmatched)
        );
    }
}
