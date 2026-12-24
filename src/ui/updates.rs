//! The Updates page: the account's status ("story") updates, newest first,
//! and the viewer and composer beside them.
//!
//! Statuses live for 24 hours. The worker files them in the archive and the
//! page reads one list per poster: a ring marks a poster with something new,
//! and opening one marks their posts viewed here and on WhatsApp.

use egui::{Align, Color32, Frame, Key, Layout, Margin, Rect, RichText, Sense, Vec2, pos2, vec2};

use crate::app::App;
use crate::i18n::{Locale, gettext};
use crate::model::{Action, ChatId, Content, STATUS_LIFE_SECS, StatusUpdate};
use crate::theme::{self, Icon, Palette};
use crate::ui::widgets;

/// The backgrounds a text status can be posted on, as 0xAARRGGBB.
pub const BACKGROUNDS: [u32; 6] = [
    0xFF1E6E4F, 0xFF1F3A5F, 0xFF5B2A6E, 0xFF7A2E1D, 0xFF2E4A2E, 0xFF3A3A3A,
];

/// The name of a background, in the reader's language, for the swatches'
/// accessible names. Each name is its own literal, so extraction finds it.
fn background_name(locale: Locale, background: u32) -> std::borrow::Cow<'static, str> {
    match BACKGROUNDS.iter().position(|known| *known == background) {
        Some(0) => gettext(locale, "Green"),
        Some(1) => gettext(locale, "Blue"),
        Some(2) => gettext(locale, "Purple"),
        Some(3) => gettext(locale, "Red"),
        Some(4) => gettext(locale, "Olive"),
        Some(5) => gettext(locale, "Gray"),
        _ => gettext(locale, "Color"),
    }
}

/// A background as a colour.
fn background_color(background: u32) -> Color32 {
    let [alpha, red, green, blue] = background.to_be_bytes();
    Color32::from_rgba_unmultiplied(red, green, blue, alpha)
}

/// The room around a pane's contents, the same on every side.
const PAD: f32 = 20.0;
/// The gap between a pane's parts.
const GAP: f32 = 12.0;
/// The height of the composer's row of controls under its card.
const CONTROLS: f32 = 36.0;
/// A post's card's corners.
const CARD_RADIUS: u8 = 10;

/// Asks for a repaint when the next status reaches its 24 hours, so an open
/// Updates page drops it without waiting for another event.
fn schedule_expiry(ctx: &egui::Context, statuses: &[StatusUpdate]) {
    let now = crate::util::now();
    if let Some(next) = statuses
        .iter()
        .filter(|status| status.is_live(now))
        .map(|status| status.timestamp + STATUS_LIFE_SECS)
        .min()
    {
        ctx.request_repaint_after(std::time::Duration::from_secs((next - now).max(1) as u64));
    }
}

/// One poster's run of statuses, oldest first, with their newest time.
#[derive(Clone, Debug)]
pub struct Group {
    pub sender: ChatId,
    pub name: String,
    pub statuses: Vec<StatusUpdate>,
}

impl Group {
    /// The newest time in the run.
    pub fn latest(&self) -> i64 {
        self.statuses
            .last()
            .map(|status| status.timestamp)
            .unwrap_or(0)
    }

    /// Whether these are our own posts.
    pub fn ours(&self) -> bool {
        self.statuses.iter().any(|status| status.from_me)
    }

    /// The name the list and the viewer give the poster: ours are "My
    /// status", as on the phone.
    pub fn title(&self, locale: Locale) -> String {
        if self.ours() {
            gettext(locale, "My status").into_owned()
        } else {
            self.name.clone()
        }
    }

    /// How many posts this device has not shown yet.
    pub fn unseen(&self) -> usize {
        self.statuses.iter().filter(|status| !status.viewed).count()
    }
}

/// Groups the statuses still inside their 24 hours by poster: ours first,
/// then the rest by their newest post, each run oldest first so the viewer
/// plays them in order.
pub fn grouped(statuses: &[StatusUpdate]) -> Vec<Group> {
    let now = crate::util::now();
    let mut groups: Vec<Group> = Vec::new();
    for status in statuses.iter().filter(|status| status.is_live(now)) {
        match groups
            .iter_mut()
            .find(|group| group.sender == status.sender)
        {
            Some(group) => group.statuses.push(status.clone()),
            None => groups.push(Group {
                sender: status.sender.clone(),
                name: status.display_name(),
                statuses: vec![status.clone()],
            }),
        }
    }
    for group in &mut groups {
        group.statuses.sort_by_key(|status| status.timestamp);
    }
    groups.sort_by(|left, right| {
        right
            .ours()
            .cmp(&left.ours())
            .then_with(|| right.latest().cmp(&left.latest()))
    });
    groups
}

/// Names are resolved when drawn, so contact changes also reach posts that
/// were filed earlier. Keep the archived label when there is no saved name.
fn groups_for_app(app: &App) -> Vec<Group> {
    let mut groups = grouped(&app.statuses);
    for group in &mut groups {
        if !group.ours()
            && let Some(name) = app
                .contacts
                .get(&group.sender)
                .and_then(|contact| contact.full_name.as_ref())
                .filter(|name| !name.trim().is_empty())
        {
            group.name.clone_from(name);
        }
    }
    groups
}

/// Stable id of a poster's row, for tests.
pub fn row_id(sender: &str) -> egui::Id {
    egui::Id::unique(("status-row", sender))
}

/// The list pane under the header: one row per poster.
pub fn list(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    schedule_expiry(ui.ctx(), &app.statuses);
    let groups = groups_for_app(app);
    let mut actions = Vec::new();
    // The rows start right under the header, as the chat header's line.
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt("status-list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if groups.is_empty() {
                let (title, body) = if app.statuses_loaded {
                    (
                        gettext(app.locale, "No updates"),
                        gettext(
                            app.locale,
                            "Status updates from your contacts, and the ones you post, appear here for 24 hours.",
                        ),
                    )
                } else {
                    (
                        gettext(app.locale, "Loading…"),
                        gettext(app.locale, "Reading this account's status updates."),
                    )
                };
                Frame::new()
                    .inner_margin(Margin::symmetric(24, 0))
                    .show(ui, |ui| {
                        widgets::empty_state(
                            ui,
                            &palette,
                            Icon::CircleDashed,
                            title.as_ref(),
                            body.as_ref(),
                        );
                    });
                return;
            }
            for group in &groups {
                row(app, ui, group, &mut actions);
            }
        });
    app.actions.extend(actions);
}

/// What a poster's row says under their name: how many posts, and how many
/// of them are new.
fn row_summary(locale: Locale, group: &Group) -> String {
    let count = group.statuses.len();
    let summary = if count == 1 {
        gettext(locale, "1 update").into_owned()
    } else {
        gettext(locale, "{count} updates").replace("{count}", &count.to_string())
    };
    match group.unseen() {
        0 => summary,
        unseen => format!(
            "{summary} · {}",
            gettext(locale, "{count} new").replace("{count}", &unseen.to_string())
        ),
    }
}

/// One poster's row, laid out as a chat row is: their picture with a ring
/// (the accent's while something is unseen), their name, what they posted,
/// and when.
fn row(app: &mut App, ui: &mut egui::Ui, group: &Group, actions: &mut Vec<Action>) {
    use super::chats::row_layout as layout;
    let palette = app.palette;
    let locale = app.locale;
    let selected =
        app.status_viewer.as_deref() == Some(group.sender.as_str()) && !app.status_composing;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, theme::ROW_HEIGHT), Sense::hover());
    let response = ui
        .interact(rect, row_id(&group.sender), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    theme::reveal_focus(&response);
    let unseen = group.unseen() > 0;
    let stamp = crate::util::chat_stamp(locale, group.latest());
    let summary = row_summary(locale, group);
    let name = group.title(locale);
    let spoken = format!("{name}, {summary}, {stamp}");
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            spoken.as_str(),
        )
    });
    if response.clicked() {
        actions.push(Action::OpenStatusSender(group.sender.clone()));
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    if selected {
        widgets::row_highlight(ui, &palette, rect, palette.surface_active);
    } else if response.hovered() {
        widgets::row_highlight(ui, &palette, rect, palette.surface_hover);
    }
    let avatar_rect = Rect::from_center_size(
        pos2(rect.left() + layout::AVATAR_CENTER, rect.center().y),
        Vec2::splat(layout::AVATAR),
    );
    let picture = app.avatar(&group.sender);
    widgets::paint_avatar(
        ui,
        &palette,
        avatar_rect,
        &group.name,
        &group.sender,
        picture.as_deref(),
    );
    // The ring stands clear of the picture, inside the row's highlight.
    ui.painter().circle_stroke(
        avatar_rect.center(),
        layout::AVATAR / 2.0 + RING_GAP + RING_WIDTH / 2.0,
        (
            RING_WIDTH,
            if unseen {
                palette.accent
            } else {
                palette.outline
            },
        ),
    );
    let left = rect.left() + layout::TEXT_LEFT;
    let right = rect.right() - layout::RIGHT_INSET;
    let (stamp_color, line_color) = if unseen {
        (palette.accent, palette.secondary)
    } else {
        (palette.dim, palette.dim)
    };
    let stamp = ui
        .painter()
        .layout_no_wrap(stamp, theme::regular(layout::STAMP_SIZE), stamp_color);
    let name_top = rect.top() + layout::NAME_TOP;
    ui.painter().galley(
        pos2(right - stamp.size().x, name_top + 1.0),
        stamp.clone(),
        stamp_color,
    );
    let name_font = if unseen {
        theme::semibold(layout::NAME_SIZE)
    } else {
        theme::medium(layout::NAME_SIZE)
    };
    let name_width = (right - stamp.size().x - 8.0 - left).max(0.0);
    widgets::line(ui, &name, name_font, palette.text, name_width, 1).paint(
        ui,
        pos2(left, name_top),
        palette.text,
    );
    widgets::line(
        ui,
        &summary,
        theme::regular(layout::LINE_SIZE),
        line_color,
        (right - left).max(0.0),
        1,
    )
    .paint(ui, pos2(left, rect.top() + layout::LINE_TOP), line_color);
}

/// The ring around a poster's picture: its width, and its gap to the picture.
const RING_WIDTH: f32 = 2.0;
const RING_GAP: f32 = 2.0;

/// The pane beside the list: the viewer, the composer, or what Updates is.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    schedule_expiry(ui.ctx(), &app.statuses);
    // The header and the body meet with no gap: the body keeps its own room.
    ui.spacing_mut().item_spacing.y = 0.0;
    if app.status_composing {
        composer(app, ui);
    } else if let Some(sender) = app.status_viewer.clone() {
        viewer(app, ui, &sender);
    } else {
        let palette = app.palette;
        widgets::empty_state(
            ui,
            &palette,
            Icon::CircleDashed,
            gettext(app.locale, "Updates").as_ref(),
            gettext(
                app.locale,
                "Click a person to see their status. Updates disappear after 24 hours.",
            )
            .as_ref(),
        );
    }
}

/// Where the pane's header was last laid out, for layout tests.
pub(crate) fn header_rect_id() -> egui::Id {
    egui::Id::unique("updates-header")
}

/// The pane's header, as tall as the chat header and laid out as it is: a
/// picture when the pane shows a person's posts, the title with a line
/// under it, and Close at the right. Returns whether Close was clicked.
fn header(
    app: &mut App,
    ui: &mut egui::Ui,
    person: Option<(&str, &str)>,
    title: &str,
    subtitle: Option<&str>,
) -> bool {
    let palette = app.palette;
    let mut close = false;
    let rect = Frame::new()
        .fill(palette.panel)
        .inner_margin(Margin::symmetric(14, 8))
        .show(ui, |ui| {
            let room = super::pane::caption_header(ui, vec2(14.0, 8.0));
            ui.horizontal(|ui| {
                ui.set_min_height(super::conversation::HEADER_ROW);
                ui.add_space(room.left);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(room.right);
                    close = theme::icon_button(
                        ui,
                        Icon::X,
                        18.0,
                        palette.secondary,
                        palette.text,
                        gettext(app.locale, "Close").as_ref(),
                    )
                    .clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if let Some((name, id)) = person {
                            let picture = app.avatar(id);
                            widgets::avatar(ui, &palette, name, id, 40.0, picture.as_deref());
                            ui.add_space(4.0);
                        }
                        let width = ui.available_width().max(1.0);
                        ui.allocate_ui_with_layout(
                            vec2(width, 40.0),
                            match subtitle {
                                // The name and the line under it align with
                                // the picture's edges, as the chat header's.
                                Some(_) => Layout::top_down(Align::Min),
                                None => Layout::left_to_right(Align::Center),
                            },
                            |ui| match subtitle {
                                Some(subtitle) => {
                                    widgets::rich_text(
                                        ui,
                                        title,
                                        theme::semibold(15.0),
                                        palette.text,
                                    );
                                    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                                        widgets::rich_text(
                                            ui,
                                            subtitle,
                                            theme::regular(12.5),
                                            palette.secondary,
                                        );
                                    });
                                }
                                None => {
                                    widgets::rich_text(
                                        ui,
                                        title,
                                        theme::semibold(17.0),
                                        palette.text,
                                    );
                                }
                            },
                        );
                    });
                });
            });
        })
        .response
        .rect;
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_rect_id(), rect));
    // The hairline sits inside the header, as the chat header's does. A
    // vibrant chat header has none, so this one has none either.
    if !palette.vibrant() {
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(rect.x_range(), (rect.bottom() - 1.0)..=rect.bottom()),
            0.0,
            palette.outline,
        );
    }
    close
}

/// Circular WhatsApp-style Status Reshare icon button (bottom bar, matching the Like circle).
fn reshare_circle_button(ui: &mut egui::Ui, palette: &Palette, locale: Locale) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(gettext(locale, "Reshare status").as_ref());
    let fill = if response.hovered() {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().circle_filled(rect.center(), 17.5, fill);
    ui.painter()
        .circle_stroke(rect.center(), 17.5, egui::Stroke::new(1.0, palette.outline));
    theme::paint_icon(ui, Icon::Repeat2, rect, 18.0, palette.text);
    response
}

/// The pane's body under its header, with [`PAD`] on every side.
fn body(palette: &Palette, ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(palette.panel)
        .inner_margin(Margin::same(PAD as i8))
        .show(ui, |ui| {
            let size = ui.available_size();
            ui.set_min_size(size);
            ui.set_max_size(size);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            contents(ui);
        });
}

/// Where the shown post's card was last laid out, for layout tests.
pub(crate) fn card_rect_id() -> egui::Id {
    egui::Id::unique("updates-card")
}

/// The poster's run of statuses, one at a time, with a bar for each.
fn viewer(app: &mut App, ui: &mut egui::Ui, sender: &str) {
    let palette = app.palette;
    let locale = app.locale;
    let groups = groups_for_app(app);
    let Some(group) = groups
        .into_iter()
        .find(|group| group.sender == sender && !group.statuses.is_empty())
    else {
        // The poster's statuses expired or were revoked: the page closes the
        // viewer after drawing, as it applies every action.
        app.actions.push(Action::CloseStatusViewer);
        return;
    };
    // A local clamp keeps the drawing safe; the stored position is
    // normalized where actions are applied.
    let index = app.status_index.min(group.statuses.len() - 1);
    let status = group.statuses[index].clone();
    // What is drawn is seen: the app marks it, when the window shows it.
    if !status.viewed {
        app.actions.push(Action::MarkStatusViewed {
            id: status.id.clone(),
            sender: group.sender.clone(),
        });
    }
    let stamp = crate::util::chat_stamp(locale, status.timestamp);
    let title = group.title(locale);
    let can_reshare = matches!(
        status.content,
        Content::Text { .. } | Content::Image { .. } | Content::Video { .. }
    );
    if header(
        app,
        ui,
        Some((&group.name, &group.sender)),
        &title,
        Some(&stamp),
    ) {
        app.actions.push(Action::CloseStatusViewer);
    }
    let mut actions = Vec::new();
    body(&palette, ui, |ui| {
        progress(ui, &palette, group.statuses.len(), index);
        ui.add_space(GAP);
        let own_likes = if status.from_me {
            app.status_reactions
                .get(&status.id)
                .cloned()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let show_viewers = status.from_me && app.account().settings.show_status_viewers;
        let show_delivered = show_viewers && app.account().settings.show_status_delivered;
        let all_viewers = if show_viewers {
            app.status_views
                .get(&status.id)
                .cloned()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let confirmed_viewers: Vec<_> = all_viewers
            .iter()
            .filter(|v| v.view_count > 0)
            .cloned()
            .collect();
        let delivered_only: Vec<_> = if show_delivered {
            all_viewers
                .iter()
                .filter(|v| v.view_count == 0 && v.delivered_at.is_some())
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let footer_h = if !status.from_me {
            98.0
        } else if show_viewers || !own_likes.is_empty() || can_reshare {
            44.0
        } else {
            0.0
        };
        let avail = ui.available_size();
        let card_size = vec2(avail.x, (avail.y - footer_h).max(80.0));
        let (card, _) = ui.allocate_exact_size(card_size, Sense::hover());
        ui.ctx()
            .data_mut(|data| data.insert_temp(card_rect_id(), card));
        post(app, ui, card, &status, &mut actions);
        // Previous and Next ride on the card's edges, as on the phone.
        let arrow = |ui: &mut egui::Ui, center: egui::Pos2, icon: Icon, label: &str| {
            let rect = Rect::from_center_size(center, Vec2::splat(ARROW));
            ui.painter()
                .circle_filled(center, ARROW / 2.0, Color32::from_black_alpha(90));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            theme::icon_button(
                &mut child,
                icon,
                18.0,
                Color32::WHITE,
                Color32::WHITE,
                label,
            )
            .clicked()
        };
        let inset = GAP + ARROW / 2.0;
        if index > 0
            && arrow(
                ui,
                pos2(card.left() + inset, card.center().y),
                Icon::ChevronLeft,
                gettext(locale, "Previous").as_ref(),
            )
        {
            actions.push(Action::PreviousStatus);
        }
        if index + 1 < group.statuses.len()
            && arrow(
                ui,
                pos2(card.right() - inset, card.center().y),
                Icon::ChevronRight,
                gettext(locale, "Next").as_ref(),
            )
        {
            actions.push(Action::NextStatus);
        }
        if !status.from_me {
            ui.add_space(8.0);
            status_reply_bar(app, ui, &status, can_reshare, &mut actions);
        } else if show_viewers || !own_likes.is_empty() || can_reshare {
            if app.status_viewers_open && (show_viewers || !own_likes.is_empty()) {
                status_viewers_sheet(
                    app,
                    ui,
                    card,
                    &confirmed_viewers,
                    &delivered_only,
                    &own_likes,
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                if show_viewers {
                    let count_text = if !delivered_only.is_empty() {
                        format!(
                            "{} (+{}) {}",
                            confirmed_viewers.len(),
                            delivered_only.len(),
                            gettext(locale, "views")
                        )
                    } else {
                        format!("{} {}", confirmed_viewers.len(), gettext(locale, "views"))
                    };
                    let active = app.status_viewers_open;
                    let fill = if active {
                        palette.accent.gamma_multiply(0.18)
                    } else {
                        palette.surface
                    };
                    let stroke = if active {
                        palette.accent
                    } else {
                        palette.outline
                    };
                    let resp = Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, stroke))
                        .corner_radius(egui::CornerRadius::same(16))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                theme::icon(
                                    ui,
                                    Icon::Eye,
                                    15.0,
                                    if active { palette.accent } else { palette.text },
                                );
                                theme::text(
                                    ui,
                                    count_text,
                                    theme::medium(12.5),
                                    if active { palette.accent } else { palette.text },
                                );
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(gettext(locale, "Viewers and repeat views").as_ref());
                    if resp.clicked() {
                        app.status_viewers_open = !app.status_viewers_open;
                    }
                }
                if !own_likes.is_empty() {
                    let tooltip = own_likes
                        .iter()
                        .map(|(_, name, emoji)| format!("{emoji} {name}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let label = format!("{} {}", own_likes.len(), gettext(locale, "reactions"));
                    let resp = Frame::new()
                        .fill(palette.surface)
                        .stroke(egui::Stroke::new(1.0, palette.outline))
                        .corner_radius(egui::CornerRadius::same(16))
                        .inner_margin(Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let heart = widgets::line(
                                    ui,
                                    "💚",
                                    theme::regular(15.0),
                                    palette.text,
                                    24.0,
                                    1,
                                );
                                let (hrect, _) =
                                    ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                heart.paint(ui, hrect.center() - heart.size() / 2.0, palette.text);
                                widgets::rich_text(ui, &label, theme::medium(12.5), palette.text);
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tooltip);
                    if resp.clicked() {
                        app.status_viewers_open = !app.status_viewers_open;
                    }
                }
                if can_reshare {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if reshare_circle_button(ui, &palette, locale).clicked() {
                            actions.push(Action::ReshareStatus {
                                id: status.id.clone(),
                            });
                        }
                    });
                }
            });
        }
    });
    // Arrow keys step through the run while no field holds the keyboard.
    if !ui.memory(|memory| memory.focused().is_some()) {
        if ui.input(|input| input.key_pressed(Key::ArrowRight)) && index + 1 < group.statuses.len()
        {
            actions.push(Action::NextStatus);
        }
        if ui.input(|input| input.key_pressed(Key::ArrowLeft)) && index > 0 {
            actions.push(Action::PreviousStatus);
        }
    }
    app.actions.extend(actions);
}

/// The round buttons on a card's edges that step through a run.
const ARROW: f32 = 36.0;

/// Official WhatsApp Status quick reaction emojis (sent as quoted status DM replies)
/// plus the dedicated Status Like heart (`💚`, sent to `status@broadcast`).
const STATUS_QUICK_EMOJIS: [&str; 8] = ["😍", "😂", "😮", "😢", "🙏", "👏", "🎉", "💯"];

/// Expandable overlay sheet over the bottom of `card` listing who viewed this status,
/// how many times each person viewed it, who liked it, and (optionally) delivered-only
/// contacts whose read receipts are turned off.
fn status_viewers_sheet(
    app: &mut App,
    ui: &mut egui::Ui,
    card: Rect,
    confirmed: &[crate::model::StatusViewer],
    delivered_only: &[crate::model::StatusViewer],
    likes: &[(String, String, String)],
) {
    let palette = app.palette;
    let locale = app.locale;
    let sheet_w = (card.width() - 24.0).clamp(240.0, 440.0);
    let sheet_h = (card.height() * 0.62).clamp(180.0, 340.0);
    let sheet_rect = Rect::from_min_size(
        pos2(
            card.center().x - sheet_w * 0.5,
            card.bottom() - sheet_h - 8.0,
        ),
        vec2(sheet_w, sheet_h),
    );
    let mut close_sheet = false;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(sheet_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    Frame::new()
        .fill(palette.overlay)
        .stroke(egui::Stroke::new(1.0, palette.outline))
        .corner_radius(egui::CornerRadius::same(14))
        .inner_margin(Margin::same(12))
        .shadow(palette.modal_shadow())
        .show(&mut child, |ui| {
            ui.set_width((sheet_w - 24.0).max(160.0));
            ui.set_max_height((sheet_h - 24.0).max(120.0));
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Eye, 16.0, palette.accent);
                let title = format!("{} ({})", gettext(locale, "Viewed by"), confirmed.len());
                theme::text(ui, title, theme::semibold(14.0), palette.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::icon_button(
                        ui,
                        Icon::X,
                        16.0,
                        palette.secondary,
                        palette.text,
                        gettext(locale, "Close").as_ref(),
                    )
                    .clicked()
                    {
                        close_sheet = true;
                    }
                });
            });
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .id_salt("status-viewers-scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if confirmed.is_empty() && delivered_only.is_empty() && likes.is_empty() {
                        ui.add_space(12.0);
                        theme::paragraph(
                            ui,
                            gettext(locale, "No viewers recorded yet."),
                            theme::regular(13.0),
                            palette.secondary,
                        );
                        return;
                    }
                    for viewer in confirmed {
                        let reaction = likes
                            .iter()
                            .find(|(who, _, _)| who == &viewer.id)
                            .map(|(_, _, e)| e.as_str());
                        let picture = app.avatar(&viewer.id);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            widgets::avatar(
                                ui,
                                &palette,
                                &viewer.name,
                                &viewer.id,
                                28.0,
                                picture.as_deref(),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                theme::text(ui, &viewer.name, theme::medium(13.0), palette.text);
                                if let Some(ts) = viewer.last_viewed_at {
                                    theme::text(
                                        ui,
                                        crate::util::chat_stamp(locale, ts),
                                        theme::regular(11.0),
                                        palette.secondary,
                                    );
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if let Some(emoji) = reaction {
                                    let line = widgets::line(
                                        ui,
                                        emoji,
                                        theme::regular(15.0),
                                        palette.text,
                                        24.0,
                                        1,
                                    );
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    line.paint(ui, r.center() - line.size() * 0.5, palette.text);
                                }
                                Frame::new()
                                    .fill(palette.accent.gamma_multiply(0.16))
                                    .corner_radius(egui::CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        theme::text(
                                            ui,
                                            format!("×{}", viewer.view_count),
                                            theme::semibold(11.0),
                                            palette.accent,
                                        );
                                    });
                            });
                        });
                        ui.add_space(6.0);
                    }
                    if !delivered_only.is_empty() {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        let sub = format!(
                            "{} ({})",
                            gettext(locale, "Delivered · Read receipts hidden"),
                            delivered_only.len()
                        );
                        theme::text(ui, sub, theme::semibold(11.5), palette.secondary);
                        ui.add_space(4.0);
                        for viewer in delivered_only {
                            let picture = app.avatar(&viewer.id);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                widgets::avatar(
                                    ui,
                                    &palette,
                                    &viewer.name,
                                    &viewer.id,
                                    26.0,
                                    picture.as_deref(),
                                );
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    theme::text(
                                        ui,
                                        &viewer.name,
                                        theme::regular(12.5),
                                        palette.text,
                                    );
                                    if let Some(ts) = viewer.delivered_at {
                                        theme::text(
                                            ui,
                                            crate::util::chat_stamp(locale, ts),
                                            theme::regular(10.5),
                                            palette.dim,
                                        );
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    Frame::new()
                                        .fill(palette.surface)
                                        .stroke(egui::Stroke::new(1.0, palette.outline))
                                        .corner_radius(egui::CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            theme::text(
                                                ui,
                                                gettext(locale, "Delivered"),
                                                theme::regular(10.5),
                                                palette.secondary,
                                            );
                                        });
                                });
                            });
                            ui.add_space(5.0);
                        }
                    }
                });
        });
    if close_sheet {
        app.status_viewers_open = false;
    }
}

/// Official WhatsApp-style Status reaction pill + reply input + Reshare & Like circle buttons.
fn status_reply_bar(
    app: &mut App,
    ui: &mut egui::Ui,
    status: &StatusUpdate,
    can_reshare: bool,
    actions: &mut Vec<Action>,
) {
    let palette = app.palette;
    let locale = app.locale;
    let liked = app
        .status_liked
        .get(&status.id)
        .is_some_and(|emoji| !emoji.is_empty());
    let just_sent = app
        .status_reply_sent
        .as_ref()
        .is_some_and(|(id, at)| id == &status.id && at.elapsed().as_secs_f32() < 2.5);
    if just_sent {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(400));
    }

    // 1) Centered full-color emoji reaction pill matching official WhatsApp Status
    ui.vertical_centered(|ui| {
        Frame::new()
            .fill(palette.surface)
            .stroke(egui::Stroke::new(1.0, palette.outline))
            .corner_radius(egui::CornerRadius::same(22))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for emoji in STATUS_QUICK_EMOJIS {
                        let line =
                            widgets::line(ui, emoji, theme::regular(22.0), palette.text, 40.0, 1);
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                        if response.hovered() {
                            ui.painter()
                                .circle_filled(rect.center(), 17.0, palette.surface_hover);
                        }
                        line.paint(ui, rect.center() - line.size() / 2.0, palette.text);
                        let response = response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(gettext(locale, "Send quick reaction").as_ref());
                        if response.clicked() {
                            // Official WhatsApp sends the 8 status quick reactions as quoted status DM replies.
                            actions.push(Action::ReplyStatus {
                                id: status.id.clone(),
                                sender: status.sender.clone(),
                                text: emoji.to_owned(),
                            });
                        }
                    }
                });
            });
    });

    ui.add_space(8.0);

    // 2) Reply text input + Send button + Reshare circle + Official WhatsApp Status Like Heart button
    ui.horizontal(|ui| {
        ui.set_min_height(38.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        let buttons_w = if can_reshare { 132.0 } else { 88.0 };
        let input_w = (ui.available_width() - buttons_w).max(120.0);

        let hint = if just_sent {
            gettext(locale, "Sent!")
        } else {
            gettext(locale, "Reply to status…")
        };
        let response = ui.add_sized(
            vec2(input_w, 36.0),
            egui::TextEdit::singleline(&mut app.status_reply)
                .hint_text(RichText::new(hint.as_ref()).color(if just_sent {
                    palette.accent
                } else {
                    palette.dim
                }))
                .margin(Margin::symmetric(14, 8)),
        );
        let submit = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let can_send = !app.status_reply.trim().is_empty();
        let send_clicked = theme::icon_button(
            ui,
            Icon::Send,
            19.0,
            if can_send {
                palette.accent
            } else {
                palette.dim
            },
            palette.accent,
            gettext(locale, "Send reply").as_ref(),
        )
        .clicked();
        if (submit || send_clicked) && can_send {
            actions.push(Action::ReplyStatus {
                id: status.id.clone(),
                sender: status.sender.clone(),
                text: app.status_reply.clone(),
            });
        }

        // Official WhatsApp-style circular Reshare button beside the Heart
        if can_reshare && reshare_circle_button(ui, &palette, locale).clicked() {
            actions.push(Action::ReshareStatus {
                id: status.id.clone(),
            });
        }

        // Official WhatsApp Status Like button (sends 💚 status@broadcast reaction)
        let (like_rect, like_resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
        let like_label = if liked {
            gettext(locale, "Liked (click to unlike)")
        } else {
            gettext(locale, "Like status")
        };
        let like_resp = like_resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(like_label.as_ref());
        let circle_fill = if liked {
            palette.accent
        } else if like_resp.hovered() {
            palette.surface_hover
        } else {
            palette.surface
        };
        ui.painter()
            .circle_filled(like_rect.center(), 17.5, circle_fill);
        if !liked {
            ui.painter().circle_stroke(
                like_rect.center(),
                17.5,
                egui::Stroke::new(1.0, palette.outline),
            );
            theme::paint_icon(ui, Icon::Heart, like_rect, 18.0, palette.text);
        } else {
            // Paint crisp white heart inside WhatsApp green circle
            theme::paint_icon(ui, Icon::Heart, like_rect, 18.0, Color32::WHITE);
        }
        if like_resp.clicked() {
            actions.push(Action::ReactStatus {
                id: status.id.clone(),
                sender: status.sender.clone(),
                emoji: if liked {
                    String::new()
                } else {
                    "💚".to_owned()
                },
            });
        }
    });
}

/// One post on its card filling `card`: text on its background, a picture
/// or video with its caption, or what WhatsApp sent that this page does not
/// show.
fn post(
    app: &App,
    ui: &mut egui::Ui,
    card: Rect,
    status: &StatusUpdate,
    actions: &mut Vec<Action>,
) {
    let palette = app.palette;
    let locale = app.locale;
    let radius = egui::CornerRadius::same(CARD_RADIUS);
    // Room for the arrows on both sides of whatever the card holds.
    let inner = card.shrink2(vec2(GAP * 2.0 + ARROW, PAD));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Center)),
    );
    let ui = &mut child;
    match &status.content {
        Content::Text { text, .. } => {
            ui.painter().rect_filled(
                card,
                radius,
                background_color(status.background.unwrap_or(BACKGROUNDS[0])),
            );
            // Laid out as a message body is, so Arabic and Hebrew read
            // right to left (#1409), with each row centred on the card.
            let laid = widgets::paragraph(
                ui,
                text,
                theme::semibold(22.0),
                Color32::WHITE,
                inner.width(),
                Align::Center,
            );
            let height = laid.size().y;
            // Long statuses scroll inside the card instead of leaving it.
            egui::ScrollArea::vertical()
                .id_salt(("status-text", &status.id))
                .max_height(inner.height())
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(((inner.height() - height) / 2.0).max(0.0));
                        laid.show(ui, Color32::WHITE);
                    });
                });
        }
        Content::Image { caption, media, .. } => {
            ui.painter().rect_filled(card, radius, palette.surface);
            let caption_height = caption
                .as_ref()
                .map_or(0.0, |caption| caption_height(ui, &palette, inner, caption));
            let path = media.path.as_deref().filter(|path| path.is_file());
            let room = vec2(inner.width(), (inner.height() - caption_height).max(0.0));
            // A picture and its caption sit together in the card's middle;
            // a picture of unknown size fills the room.
            let picture = match (path, media.width, media.height) {
                (Some(_), Some(width), Some(height)) if width > 0 && height > 0 => {
                    let size = vec2(width as f32, height as f32);
                    let scale = (room.x / size.x).min(room.y / size.y);
                    size * scale
                }
                _ => room,
            };
            let top = inner.top() + ((inner.height() - picture.y - caption_height) / 2.0).max(0.0);
            let picture_area =
                Rect::from_center_size(pos2(inner.center().x, top + picture.y / 2.0), picture);
            match path {
                Some(path) => {
                    ui.put(
                        picture_area,
                        widgets::file_image(ui, path).fit_to_exact_size(picture_area.size()),
                    );
                }
                None => missing(
                    ui,
                    &palette,
                    picture_area,
                    MissingMedia {
                        failed: media.path.is_some() || status.download_failed,
                        downloading: gettext(locale, "Downloading the picture…"),
                        could_not: gettext(locale, "Could not download the picture"),
                        try_again: gettext(locale, "Try again"),
                    },
                    &status.id,
                    actions,
                ),
            }
            if let Some(caption) = caption {
                caption_below(ui, &palette, inner, picture_area, caption);
            }
        }
        Content::Video { caption, media, .. } => {
            ui.painter().rect_filled(card, radius, palette.surface);
            let caption_height = caption
                .as_ref()
                .map_or(0.0, |caption| caption_height(ui, &palette, inner, caption));
            let path = media.path.as_deref().filter(|path| path.is_file());
            let room = vec2(inner.width(), (inner.height() - caption_height).max(0.0));
            let playing = path.and_then(|_| app.video.status(&status.id));
            // The decoded frame knows the clip's shape; until then the size
            // WhatsApp sent, and a clip of unknown size fills the room.
            let shape = playing
                .as_ref()
                .and_then(|playing| playing.frame.as_ref())
                .map(|frame| frame.resolution_vec2())
                .or_else(|| match (media.width, media.height) {
                    (Some(width), Some(height)) if width > 0 && height > 0 => {
                        Some(vec2(width as f32, height as f32))
                    }
                    _ => None,
                })
                .filter(|shape| shape.x > 0.0 && shape.y > 0.0);
            let picture = shape.map_or(room, |shape| {
                shape * (room.x / shape.x).min(room.y / shape.y)
            });
            let top = inner.top() + ((inner.height() - picture.y - caption_height) / 2.0).max(0.0);
            let picture_area =
                Rect::from_center_size(pos2(inner.center().x, top + picture.y / 2.0), picture);
            match path {
                Some(path) => clip(
                    app,
                    ui,
                    ClipArea {
                        picture: picture_area,
                        controls: controls_area(picture_area, inner),
                    },
                    status,
                    path,
                    playing,
                    actions,
                ),
                None => {
                    let failed = media.path.is_some() || status.download_failed;
                    // A clip downloads once its post is on screen.
                    if !failed {
                        actions.push(Action::FetchStatusVideo {
                            id: status.id.clone(),
                        });
                    }
                    missing(
                        ui,
                        &palette,
                        picture_area,
                        MissingMedia {
                            failed,
                            downloading: gettext(locale, "Downloading the video…"),
                            could_not: gettext(locale, "Could not download the video"),
                            try_again: gettext(locale, "Try again"),
                        },
                        &status.id,
                        actions,
                    );
                }
            }
            if let Some(caption) = caption {
                caption_below(ui, &palette, inner, picture_area, caption);
            }
        }
        other => {
            ui.painter().rect_filled(card, radius, palette.surface);
            ui.add_space(((inner.height() - 20.0) / 2.0).max(0.0));
            theme::text(
                ui,
                other.summary_in(locale).as_str(),
                theme::regular(14.0),
                palette.secondary,
            );
        }
    }
}

/// A caption laid out as a message body is, so right-to-left text reads in
/// its order (#1409), each row centred under the picture.
fn caption_text(ui: &egui::Ui, palette: &Palette, inner: Rect, caption: &str) -> widgets::Line {
    widgets::paragraph(
        ui,
        caption,
        theme::regular(14.0),
        palette.text,
        inner.width(),
        Align::Center,
    )
}

/// The room a caption takes under a post's picture or video.
fn caption_height(ui: &egui::Ui, palette: &Palette, inner: Rect, caption: &str) -> f32 {
    GAP + caption_text(ui, palette, inner, caption).size().y
}

/// A caption under the picture or video it describes.
fn caption_below(ui: &mut egui::Ui, palette: &Palette, inner: Rect, above: Rect, caption: &str) {
    let mut below = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(inner.left(), above.bottom() + GAP),
                inner.max,
            ))
            .layout(Layout::top_down(Align::Center)),
    );
    caption_text(&below, palette, inner, caption).show(&mut below, palette.text);
}

/// What a post says while its picture or video is not here.
struct MissingMedia<'a> {
    failed: bool,
    downloading: std::borrow::Cow<'a, str>,
    could_not: std::borrow::Cow<'a, str>,
    try_again: std::borrow::Cow<'a, str>,
}

/// A picture or video still downloading, or one that could not, with Try
/// again while the post is live.
fn missing(
    ui: &mut egui::Ui,
    palette: &Palette,
    area: Rect,
    texts: MissingMedia<'_>,
    id: &str,
    actions: &mut Vec<Action>,
) {
    let message = if texts.failed {
        texts.could_not
    } else {
        texts.downloading
    };
    let mut middle = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(Layout::top_down(Align::Center)),
    );
    let height = if texts.failed { 64.0 } else { 20.0 };
    middle.add_space(((area.height() - height) / 2.0).max(0.0));
    theme::text(
        &mut middle,
        message.as_ref(),
        theme::regular(14.0),
        palette.secondary,
    );
    if texts.failed {
        middle.add_space(8.0);
    }
    if texts.failed
        && theme::icon_button(
            &mut middle,
            Icon::Refresh,
            18.0,
            palette.secondary,
            palette.text,
            texts.try_again.as_ref(),
        )
        .clicked()
    {
        actions.push(Action::RetryStatusMedia { id: id.to_owned() });
    }
}

/// The narrowest bar that holds the video's play button, time, seek track,
/// speed and sound without overlapping.
const CONTROLS_MIN_WIDTH: f32 = 240.0;

/// Where a status clip's controls go: along the clip's foot, but at least
/// [`CONTROLS_MIN_WIDTH`] wide (as far as the card allows), so a tall clip in
/// a short window keeps its seek track and buttons apart.
fn controls_area(picture: Rect, room: Rect) -> Rect {
    let width = picture
        .width()
        .max(CONTROLS_MIN_WIDTH)
        .min(room.width().max(picture.width()));
    let left = (picture.center().x - width / 2.0)
        .max(room.left())
        .min(room.right() - width);
    Rect::from_min_max(
        pos2(left, picture.top()),
        pos2(left + width, picture.bottom()),
    )
}

/// Where a status clip draws: the picture, and the bar under its controls.
struct ClipArea {
    picture: Rect,
    controls: Rect,
}

/// A downloaded video status, played by the chats' video player: it starts
/// on its own when its post is reached, a click on it pauses or plays it,
/// and the chats' controls run along its bottom.
fn clip(
    app: &App,
    ui: &mut egui::Ui,
    ClipArea {
        picture: area,
        controls,
    }: ClipArea,
    status: &StatusUpdate,
    path: &std::path::Path,
    playing: Option<crate::video::Status>,
    actions: &mut Vec<Action>,
) {
    let palette = app.palette;
    let play = || Action::PlayVideo {
        message: status.id.clone(),
        path: path.to_owned(),
    };
    // Once per visit: a clip that ended, or that the system player took,
    // waits for a click instead of starting over.
    if app.video_status.as_deref() != Some(status.id.as_str()) {
        actions.push(play());
    }
    // The player pauses a clip it is not told is on screen.
    app.video.saw(&status.id);
    let frame = playing.as_ref().and_then(|playing| playing.frame.clone());
    match &frame {
        Some(frame) => {
            ui.painter().image(
                frame.id(),
                area,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().rect_filled(area, 8.0, palette.shadow);
        }
    }
    let response = ui
        .interact(
            area,
            ui.scope_id().with(("status-video", &status.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let label = gettext(app.locale, "Play or pause the video");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.as_ref())
    });
    theme::reveal_focus(&response);
    if response.clicked() {
        actions.push(play());
    }
    let disc = Rect::from_center_size(area.center(), Vec2::splat(64.0));
    match playing {
        Some(playing) => {
            if frame.is_none() {
                theme::paint_spinner(ui, disc, 28.0, palette.text);
            }
            crate::ui::conversation::video_controls(
                ui,
                &crate::ui::conversation::VideoControls {
                    player: &app.video,
                    locale: app.locale,
                    accent: palette.accent,
                    expanded: false,
                    window: false,
                },
                &status.id,
                path,
                controls,
                &playing,
                actions,
            );
        }
        None => {
            ui.painter()
                .circle_filled(disc.center(), 32.0, palette.shadow);
            theme::paint_icon(ui, Icon::Play, disc, 28.0, palette.text);
        }
    }
}

/// One bar per post in the run: filled for what has been shown.
fn progress(ui: &mut egui::Ui, palette: &Palette, count: usize, index: usize) {
    let count = count.max(1);
    let spacing = 4.0;
    let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
    let width = (strip.width() - spacing * (count - 1) as f32) / count as f32;
    for position in 0..count {
        let left = strip.left() + position as f32 * (width + spacing);
        let bar = Rect::from_min_size(pos2(left, strip.top()), vec2(width, strip.height()));
        let fill = if position <= index {
            palette.accent
        } else {
            palette.outline
        };
        ui.painter().rect_filled(bar, 1.5, fill);
    }
}

/// Where a new status is written: text on a background, or a picture/video
/// with a caption, and the button that posts it.
fn composer(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    if header(app, ui, None, gettext(locale, "New status").as_ref(), None) {
        app.actions.push(Action::ComposeStatus);
    }
    let posting = app.status_posting.is_some();
    let mut actions = Vec::new();
    body(&palette, ui, |ui| {
        let card_height = (ui.available_height() - GAP - CONTROLS).max(0.0);
        let (card, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), card_height), Sense::hover());
        ui.ctx()
            .data_mut(|data| data.insert_temp(card_rect_id(), card));
        ui.add_space(GAP);
        let radius = egui::CornerRadius::same(CARD_RADIUS);
        if let Some(path) = app.status_image.clone() {
            ui.painter().rect_filled(card, radius, palette.surface);
            let area = card.shrink(PAD);
            ui.put(area, widgets::file_image(ui, &path).max_size(area.size()));
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), CONTROLS),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    if theme::icon_button(
                        ui,
                        Icon::Trash,
                        18.0,
                        palette.secondary,
                        palette.text,
                        gettext(locale, "Remove the picture").as_ref(),
                    )
                    .clicked()
                    {
                        app.status_image = None;
                    }
                    audience_button(app, ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        let post = ui.add_enabled_ui(!posting, |ui| {
                            theme::icon_button(
                                ui,
                                Icon::Send,
                                18.0,
                                palette.accent,
                                palette.accent,
                                gettext(locale, "Post").as_ref(),
                            )
                        });
                        if post.inner.clicked() {
                            let caption = (!app.status_caption.trim().is_empty())
                                .then(|| app.status_caption.trim().to_owned());
                            actions.push(Action::PostStatusImage {
                                path: path.clone(),
                                caption,
                            });
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut app.status_caption)
                                .hint_text(gettext(locale, "Caption").as_ref())
                                .desired_width(ui.available_width()),
                        );
                    });
                },
            );
            return;
        }
        if let Some((path, duration)) = app.status_video.clone() {
            const PREVIEW_ID: &str = "status-compose-video";
            ui.painter().rect_filled(card, radius, palette.surface);
            let area = card.shrink(PAD);
            let playing = app.video.status(PREVIEW_ID);
            if playing.is_some() {
                app.video.saw(PREVIEW_ID);
            }
            let frame = playing.as_ref().and_then(|state| state.frame.clone());
            let video_rect = match &frame {
                Some(tex) => {
                    let shape = tex.resolution_vec2();
                    let scale =
                        (area.width() / shape.x.max(1.0)).min(area.height() / shape.y.max(1.0));
                    Rect::from_center_size(area.center(), shape * scale)
                }
                None => area,
            };
            match &frame {
                Some(tex) => {
                    ui.painter().image(
                        tex.id(),
                        video_rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => {
                    let box_rect = Rect::from_center_size(
                        area.center(),
                        vec2(area.width().min(360.0), area.height().min(220.0)),
                    );
                    ui.painter().rect_filled(
                        box_rect,
                        egui::CornerRadius::same(12),
                        palette.window.gamma_multiply(0.65),
                    );
                    let disc = Rect::from_center_size(
                        pos2(box_rect.center().x, box_rect.center().y - 18.0),
                        Vec2::splat(56.0),
                    );
                    ui.painter().circle_filled(
                        disc.center(),
                        28.0,
                        palette.accent.gamma_multiply(0.22),
                    );
                    theme::paint_icon(ui, Icon::Play, disc, 26.0, palette.accent);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("video.mp4");
                    let sub = match duration {
                        Some(secs) if secs > 0 => format!(
                            "{} · {}",
                            gettext(locale, "Video status"),
                            crate::util::duration(secs)
                        ),
                        _ => gettext(locale, "Video status · Click to preview").into_owned(),
                    };
                    let mut info = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_max(
                                pos2(box_rect.left() + 12.0, disc.bottom() + 10.0),
                                pos2(box_rect.right() - 12.0, box_rect.bottom() - 8.0),
                            ))
                            .layout(Layout::top_down(Align::Center)),
                    );
                    widgets::line(
                        &info,
                        name,
                        theme::semibold(13.5),
                        palette.text,
                        box_rect.width() - 24.0,
                        1,
                    )
                    .show(&mut info, palette.text);
                    info.add_space(3.0);
                    theme::text(&mut info, sub, theme::regular(12.0), palette.secondary);
                }
            }
            let click_resp = ui
                .interact(
                    video_rect,
                    ui.scope_id().with("status-compose-video-click"),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if click_resp.clicked() {
                actions.push(Action::PlayVideo {
                    message: PREVIEW_ID.to_owned(),
                    path: path.clone(),
                });
            }
            if let Some(state) = playing {
                crate::ui::conversation::video_controls(
                    ui,
                    &crate::ui::conversation::VideoControls {
                        player: &app.video,
                        locale,
                        accent: palette.accent,
                        expanded: false,
                        window: false,
                    },
                    PREVIEW_ID,
                    &path,
                    controls_area(video_rect, area),
                    &state,
                    &mut actions,
                );
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), CONTROLS),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    if theme::icon_button(
                        ui,
                        Icon::Trash,
                        18.0,
                        palette.secondary,
                        palette.text,
                        gettext(locale, "Remove the video").as_ref(),
                    )
                    .clicked()
                    {
                        app.status_video = None;
                    }
                    audience_button(app, ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        let post = ui.add_enabled_ui(!posting, |ui| {
                            theme::icon_button(
                                ui,
                                Icon::Send,
                                18.0,
                                palette.accent,
                                palette.accent,
                                gettext(locale, "Post").as_ref(),
                            )
                        });
                        if post.inner.clicked() {
                            let caption = (!app.status_caption.trim().is_empty())
                                .then(|| app.status_caption.trim().to_owned());
                            actions.push(Action::PostStatusVideo {
                                path: path.clone(),
                                duration,
                                caption,
                            });
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut app.status_caption)
                                .hint_text(gettext(locale, "Caption").as_ref())
                                .desired_width(ui.available_width()),
                        );
                    });
                },
            );
            return;
        }
        ui.painter()
            .rect_filled(card, radius, background_color(app.status_background));
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(card.shrink(PAD)));
        field.add(
            egui::TextEdit::multiline(&mut app.status_text)
                .hint_text(
                    RichText::new(gettext(locale, "Type a status").as_ref())
                        .color(Color32::from_white_alpha(160)),
                )
                .text_color(Color32::WHITE)
                .font(theme::semibold(18.0))
                .align(egui::Align2::CENTER_TOP)
                .min_size(card.shrink(PAD).size())
                .desired_width(f32::INFINITY)
                .frame(egui::Frame::NONE),
        );
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), CONTROLS),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for background in BACKGROUNDS {
                    swatch(app, ui, background);
                }
                ui.add_space(6.0);
                audience_button(app, ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    let ready = !posting && !app.status_text.trim().is_empty();
                    let post = ui.add_enabled_ui(ready, |ui| {
                        theme::icon_button(
                            ui,
                            Icon::Send,
                            18.0,
                            palette.accent,
                            palette.accent,
                            gettext(locale, "Post").as_ref(),
                        )
                    });
                    if post.inner.clicked() {
                        actions.push(Action::PostStatusText {
                            text: app.status_text.trim().to_owned(),
                            background: app.status_background,
                        });
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Image,
                        18.0,
                        palette.secondary,
                        palette.text,
                        gettext(locale, "Add a photo or video").as_ref(),
                    )
                    .clicked()
                    {
                        actions.push(Action::PickStatusImage);
                    }
                });
            },
        );
    });
    if app.status_audience_open {
        audience_modal(app, ui.ctx(), &mut actions);
    }
    app.actions.extend(actions);
}

/// Short human-readable label for the currently selected Status audience.
fn audience_label(locale: Locale, audience: &crate::settings::StatusAudience) -> String {
    use crate::settings::StatusAudience;
    match audience {
        StatusAudience::PhoneDefault => gettext(locale, "Status (Phone default)").into_owned(),
        StatusAudience::AllContacts => gettext(locale, "Status (All contacts)").into_owned(),
        StatusAudience::Except { excluded } => {
            format!("{} ({})", gettext(locale, "Except"), excluded.len())
        }
        StatusAudience::Only { included } => {
            format!("{} ({})", gettext(locale, "Only"), included.len())
        }
    }
}

/// Interactive pill in the Status composer to customize who sees this Status.
fn audience_button(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let label = audience_label(app.locale, &app.account().settings.status_audience);
    let custom = !matches!(
        app.account().settings.status_audience,
        crate::settings::StatusAudience::PhoneDefault
    );
    let btn = ui
        .add(
            egui::Button::new(
                RichText::new(label)
                    .font(theme::medium(12.5))
                    .color(if custom { palette.accent } else { palette.text }),
            )
            .fill(if custom {
                palette.accent.gamma_multiply(0.14)
            } else {
                palette.surface
            })
            .stroke(egui::Stroke::new(
                1.0,
                if custom {
                    palette.accent.gamma_multiply(0.5)
                } else {
                    palette.outline
                },
            ))
            .corner_radius(egui::CornerRadius::same(14))
            .min_size(vec2(0.0, 28.0)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(gettext(app.locale, "Choose who can see your status").as_ref());
    if btn.clicked() {
        app.status_audience_open = !app.status_audience_open;
    }
}

/// Modal dialog for customizing Status privacy (All / Except / Only specific contacts).
fn audience_modal(app: &mut App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    use crate::settings::StatusAudience;
    let palette = app.palette;
    let locale = app.locale;
    let mut current = app.account().settings.status_audience.clone();
    let mut close = ctx.input(|i| i.key_pressed(Key::Escape));

    let frame = Frame::new()
        .fill(palette.overlay)
        .stroke(egui::Stroke::new(1.0, palette.outline))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(18))
        .shadow(palette.modal_shadow());

    egui::Window::new(gettext(locale, "Status privacy").as_ref())
        .id(egui::Id::unique("status-audience-modal"))
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .frame(frame)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(380.0_f32.min((ctx.content_rect().width() - 48.0).max(260.0)));
            ui.horizontal(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Status privacy").as_ref(),
                    theme::bold(18.0),
                    palette.text,
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close |= theme::icon_button(
                        ui,
                        Icon::X,
                        18.0,
                        palette.secondary,
                        palette.text,
                        gettext(locale, "Close").as_ref(),
                    )
                    .clicked();
                });
            });
            ui.add_space(10.0);

            let mut changed = false;
            let is_phone = matches!(current, StatusAudience::PhoneDefault);
            let is_all = matches!(current, StatusAudience::AllContacts);
            let is_except = matches!(current, StatusAudience::Except { .. });
            let is_only = matches!(current, StatusAudience::Only { .. });

            if ui
                .radio(is_phone, gettext(locale, "Phone default").as_ref())
                .clicked()
                && !is_phone
            {
                current = StatusAudience::PhoneDefault;
                changed = true;
            }
            if ui
                .radio(is_all, gettext(locale, "My contacts (all)").as_ref())
                .clicked()
                && !is_all
            {
                current = StatusAudience::AllContacts;
                changed = true;
            }
            if ui
                .radio(is_except, gettext(locale, "My contacts except…").as_ref())
                .clicked()
                && !is_except
            {
                let prev = match &current {
                    StatusAudience::Except { excluded } => excluded.clone(),
                    _ => Vec::new(),
                };
                current = StatusAudience::Except { excluded: prev };
                changed = true;
            }
            if ui
                .radio(is_only, gettext(locale, "Only share with…").as_ref())
                .clicked()
                && !is_only
            {
                let prev = match &current {
                    StatusAudience::Only { included } => included.clone(),
                    _ => Vec::new(),
                };
                current = StatusAudience::Only { included: prev };
                changed = true;
            }

            if let StatusAudience::Except { excluded: list }
            | StatusAudience::Only { included: list } = &mut current
            {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let count_text = format!("{} selected", list.len());
                    widgets::rich_text(ui, &count_text, theme::semibold(12.5), palette.accent);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !list.is_empty()
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(gettext(locale, "Clear").as_ref())
                                            .font(theme::medium(12.0))
                                            .color(palette.secondary),
                                    )
                                    .fill(Color32::TRANSPARENT),
                                )
                                .clicked()
                        {
                            list.clear();
                            changed = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.add_sized(
                    vec2(ui.available_width(), 32.0),
                    egui::TextEdit::singleline(&mut app.status_audience_search)
                        .hint_text(gettext(locale, "Search contacts…").as_ref())
                        .margin(Margin::symmetric(10, 6)),
                );
                ui.add_space(6.0);

                // Collect unique direct contacts (saved contacts + direct chats)
                let query = app.status_audience_search.trim().to_lowercase();
                let mut people: Vec<(String, String)> = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for contact in app.contacts.values() {
                    if (contact.id.ends_with("@s.whatsapp.net") || contact.id.ends_with("@lid"))
                        && seen.insert(contact.id.clone())
                    {
                        let name = app.display_name(&contact.id);
                        people.push((contact.id.clone(), name));
                    }
                }
                for chat in &app.chats {
                    if chat.kind == crate::model::ChatKind::Direct
                        && !chat.is_channel()
                        && seen.insert(chat.id.clone())
                    {
                        let name = app.chat_title(chat);
                        people.push((chat.id.clone(), name));
                    }
                }
                people.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));

                egui::ScrollArea::vertical()
                    .id_salt("status-audience-contacts")
                    .max_height(240.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (id, name) in people {
                            if !query.is_empty()
                                && !name.to_lowercase().contains(&query)
                                && !id.to_lowercase().contains(&query)
                            {
                                continue;
                            }
                            let mut checked = list.iter().any(|item| item == &id);
                            if ui.checkbox(&mut checked, &name).changed() {
                                if checked {
                                    if !list.iter().any(|item| item == &id) {
                                        list.push(id);
                                    }
                                } else {
                                    list.retain(|item| item != &id);
                                }
                                changed = true;
                            }
                        }
                    });
            }

            if changed {
                actions.push(Action::SetStatusAudience(current));
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::pill_button(ui, &palette, gettext(locale, "Done").as_ref(), true)
                    .clicked()
                {
                    close = true;
                }
            });
        });

    if close {
        app.status_audience_open = false;
        app.status_audience_search.clear();
    }
}

/// One background to pick for a text status.
fn swatch(app: &mut App, ui: &mut egui::Ui, background: u32) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let selected = app.status_background == background;
    let name = background_name(app.locale, background);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            selected,
            name.as_ref(),
        )
    });
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(name.as_ref());
    ui.painter()
        .circle_filled(rect.center(), 11.0, background_color(background));
    if selected {
        ui.painter()
            .circle_stroke(rect.center(), 14.0, (2.0, app.palette.accent));
    }
    if response.clicked() {
        app.status_background = background;
    }
}

#[cfg(test)]
mod tests {
    /// A tall clip in a short window keeps controls wide enough to use,
    /// centred on it and inside the card; a wide clip keeps its own width.
    #[test]
    fn a_tall_clip_keeps_room_for_its_controls() {
        use super::{CONTROLS_MIN_WIDTH, controls_area};
        use egui::{Rect, pos2, vec2};
        let room = Rect::from_min_size(pos2(10.0, 0.0), vec2(360.0, 240.0));
        // 9:16 at 240 points tall is 135 wide.
        let picture = Rect::from_center_size(room.center(), vec2(135.0, 240.0));
        let controls = controls_area(picture, room);
        assert_eq!(controls.width(), CONTROLS_MIN_WIDTH);
        assert_eq!(controls.center().x, picture.center().x);
        assert_eq!(controls.bottom(), picture.bottom());
        assert!(room.contains_rect(controls));
        // A card narrower than the minimum gives the controls all of it.
        let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(180.0, 240.0));
        let picture = Rect::from_center_size(narrow.center(), vec2(60.0, 240.0));
        assert_eq!(controls_area(picture, narrow), narrow);
        // A wide clip's controls are its own width.
        let picture = Rect::from_center_size(room.center(), vec2(320.0, 180.0));
        assert_eq!(controls_area(picture, room), picture);
    }

    use super::*;

    fn status(id: &str, sender: &str, timestamp: i64, viewed: bool) -> StatusUpdate {
        StatusUpdate {
            id: id.into(),
            sender: sender.into(),
            sender_name: None,
            timestamp,
            from_me: sender == "me@s.whatsapp.net",
            content: Content::text(format!("post {id}")),
            background: None,
            viewed,
            download_failed: false,
        }
    }

    #[test]
    fn groups_put_ours_first_and_play_oldest_first() {
        let now = crate::util::now();
        let statuses = vec![
            status("a-new", "ada@s.whatsapp.net", now - 100, false),
            status("mine", "me@s.whatsapp.net", now - 300, true),
            status("a-old", "ada@s.whatsapp.net", now - 200, true),
            status("b", "bob@s.whatsapp.net", now - 50, false),
        ];
        let groups = grouped(&statuses);
        assert_eq!(
            groups
                .iter()
                .map(|group| group.sender.as_str())
                .collect::<Vec<_>>(),
            [
                "me@s.whatsapp.net",
                "bob@s.whatsapp.net",
                "ada@s.whatsapp.net"
            ]
        );
        let ada = groups.last().unwrap();
        assert_eq!(
            ada.statuses
                .iter()
                .map(|status| status.id.as_str())
                .collect::<Vec<_>>(),
            ["a-old", "a-new"]
        );
        assert_eq!(ada.unseen(), 1);
        assert_eq!(ada.latest(), now - 100);
    }

    #[test]
    fn updates_prefer_current_saved_names_without_changing_the_posts() {
        use crate::model::Contact;

        let directory = tempfile::tempdir().unwrap();
        let (mut app, _commands) = App::headless(
            crate::paths::AppDirs::under(directory.path()),
            crate::settings::Settings::default(),
        );
        let now = crate::util::now();
        let saved = "12025550101@s.whatsapp.net";
        let unsaved = "12025550102@s.whatsapp.net";
        let unnamed = "12025550103@s.whatsapp.net";
        let own = "me@s.whatsapp.net";
        let post = |sender, name: Option<&str>| {
            let mut post = status(sender, sender, now, false);
            post.sender_name = name.map(str::to_owned);
            post
        };
        app.statuses = vec![
            post(saved, Some("Profile name")),
            post(unsaved, Some("Visitor")),
            post(unnamed, None),
            post(own, Some("My profile")),
        ];
        let contact = |id: &str, name: Option<&str>| Contact {
            id: id.into(),
            full_name: name.map(str::to_owned),
            push_name: Some("Profile name".into()),
            saved: name.is_some(),
            ..Contact::default()
        };
        for entry in [
            contact(saved, Some("Saved name")),
            contact(unsaved, None),
            contact(unnamed, Some("   ")),
            contact(own, Some("Own address-book name")),
        ] {
            app.contacts.insert(entry.id.clone(), entry);
        }

        let title = |app: &App, sender| {
            groups_for_app(app)
                .into_iter()
                .find(|group| group.sender == sender)
                .unwrap()
                .title(Locale::English)
        };
        assert_eq!(title(&app, saved), "Saved name");
        assert_eq!(title(&app, unsaved), "Visitor");
        assert_eq!(title(&app, unnamed), "12025550103");
        assert_eq!(title(&app, own), "My status");

        app.contacts
            .insert(saved.into(), contact(saved, Some("New name")));
        assert_eq!(title(&app, saved), "New name");
        assert_eq!(app.statuses[0].sender_name.as_deref(), Some("Profile name"));
    }

    #[test]
    fn groups_drop_posts_past_their_24_hours() {
        let now = crate::util::now();
        let statuses = vec![
            status("fresh", "ada@s.whatsapp.net", now - 60, false),
            status(
                "expired",
                "bob@s.whatsapp.net",
                now - STATUS_LIFE_SECS - 1,
                false,
            ),
        ];
        let groups = grouped(&statuses);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].statuses[0].id, "fresh");
    }
}
