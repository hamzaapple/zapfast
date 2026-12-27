//! Bilingual ("What's New" / "أبرز التحديثات") showcase modal displayed once
//! after updating to a new release, and reopenable anytime from Settings -> About.

use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Stroke, Vec2, vec2};

use crate::app::App;
use crate::i18n::Locale;
use crate::model::Action;
use crate::theme::{self, Icon, Palette};
use crate::ui::widgets;

struct Highlight {
    icon: Icon,
    badge: &'static str,
    title_en: &'static str,
    desc_en: &'static str,
    title_ar: &'static str,
    desc_ar: &'static str,
}

const HIGHLIGHTS: &[Highlight] = &[
    Highlight {
        icon: Icon::Settings,
        badge: "العربية",
        title_en: "Full Arabic Interface",
        desc_en: "Complete Arabic localization with proper right-to-left text shaping across the entire app. Auto-detects Windows Arabic or switch anytime in Settings -> Appearance -> Language.",
        title_ar: "واجهة عربية كاملة للبرنامج",
        desc_ar: "تعريب شامل لكل قوائم وإعدادات البرنامج مع دعم كامل للكتابة من اليمين لليسار (RTL). يتعرف على لغة النظام تلقائياً أو يمكنك تغييره من الإعدادات ← المظهر ← اللغة.",
    },
    Highlight {
        icon: Icon::Mic,
        badge: "Aa",
        title_en: "Free Voice Transcription",
        desc_en: "Tap the \"Aa\" button under any voice note for 100% free offline transcription via whisper.cpp (Egyptian Arabic & 90+ languages, zero API keys, cached locally) plus optional Groq turbo.",
        title_ar: "تفريغ الرسائل الصوتية لنص مجاناً",
        desc_ar: "اضغط زر «Aa» أسفل أي فويس لتحويله إلى نص مجاناً وأوفلاين عبر whisper.cpp (يدعم العامية المصرية وأكثر من 90 لغة بدون مفاتيح API) مع خيار Groq الفوري.",
    },
    Highlight {
        icon: Icon::Pin,
        badge: "Alt+P",
        title_en: "Split-Screen Side Dock & Floating Pin",
        desc_en: "Click the Pin button in the header to dock ZapFast into a true Windows split-screen column (left or right) so other apps resize neatly beside it, or float it on top at phone size.",
        title_ar: "تقسيم الشاشة الجانبي والتثبيت العايم",
        desc_ar: "اضغط أيقونة الدبوس بالأعلى لتثبيت ZapFast في جانب الشاشة (يمين أو شمال) فتتقسم البرامج الأخرى بجانبه تلقائياً، أو اجعله نافذة عائمة بحجم الهاتف فوق النوافذ.",
    },
    Highlight {
        icon: Icon::Shield,
        badge: "Ghost",
        title_en: "AyuGram-Style Privacy & Edit History",
        desc_en: "Hide blue ticks, typing, and recording indicators globally or per contact; keep remotely deleted messages visible with a Deleted badge; and view both old & new text when messages are edited.",
        title_ar: "خصوصية متقدمة وتاريخ التعديلات",
        desc_ar: "إخفاء الصحين الزرق ومؤشر الكتابة والتسجيل لكل المحادثات أو لأشخاص محددين، والاحتفاظ بالرسائل المحذوفة مع شارة «محذوفة»، وعرض النص القديم والجديد للرسائل المعدّلة.",
    },
    Highlight {
        icon: Icon::ViewOnce,
        badge: "AyuGram",
        title_en: "AyuGram-Style View-Once & Send Support",
        desc_en: "Auto-saves unopened view-once photos, videos, and voice notes synced upon linking (sent beforehand) before expiry without opened/played receipts, protects saved items from overwrite, adds inline Save As, and supports sending view-once photos, MP4 videos, and voice notes. (Live view-once sent after linking is withheld by WhatsApp servers.)",
        title_ar: "عرض وحفظ وإرسال الـ View-Once مثل AyuGram",
        desc_ar: "يحفظ ويعرض تلقائيًا صور وفيديوهات وفويسات العرض لمرة واحدة غير المفتوحة التي أُرسلت قبل الربط بمجرد مزامنة السجل عند الربط (دون إرسال إشعار فتح أو تشغيل)، مع زر «حفظ باسم…» وحماية من المسح، ودعم إرسال صور وفيديوهات MP4 وفويسات View-Once. (ملاحظة: وسائط View-Once المباشرة المرسلة بعد الربط تحجبها خوادم واتساب عن الأجهزة المرتبطة).",
    },
    Highlight {
        icon: Icon::Inbox,
        badge: "Focus",
        title_en: "Unread Private Focus Mode",
        desc_en: "Tap the Unread Private button in the Chats header to browse unread personal chats in a centered card deck, reply quickly, and jump straight to the next person.",
        title_ar: "وضع التركيز للرسائل الخاصة غير المقروءة",
        desc_ar: "زر مخصص في شريط الدردشات يعرض الرسائل الخاصة غير المقروءة كبطاقات مركزة في منتصف الشاشة لترد عليها وتنتقل للمحادثة التالية بضغطة واحدة.",
    },
    Highlight {
        icon: Icon::Repeat2,
        badge: "💚",
        title_en: "Status Viewers, Likes, Reshare & Jump",
        desc_en: "See who viewed your Status and repeat view counts (×N) plus delivered contacts, official heart likes, bottom circular Reshare for any status, video posting, audience picker, and click-to-jump from chat.",
        title_ar: "مشاهدو الحالة واللايكات وإعادة النشر",
        desc_ar: "اعرف مين شاف حالتك وكم مرة (×N) مع جهات التسليم المخفية، ولايكات القلب الرسمية، وزر Reshare دائري أسفل أي حالة، وتخصيص الجمهور، وفتح الحالة مباشرة من الشات.",
    },
    Highlight {
        icon: Icon::Sun,
        badge: "By Hamza",
        title_en: "6 Eye-Friendly Themes (By Hamza)",
        desc_en: "Curated low-glare dark & warm-paper light themes designed for zero eye strain (Warm Olive Night, Soft Espresso, Calm Slate, Deep Forest, Warm Paper, Soft Sage Light) in Settings -> Appearance -> Theme.",
        title_ar: "6 ثيمات مريحة للعين (By Hamza)",
        desc_ar: "مجموعة ثيمات هادئة بدون إضاءة مزعجة للعين (داكنة دافئة وفاتحة ورقية مريحة) متاحة فوراً في الإعدادات ← المظهر ← السمة باسم By Hamza.",
    },
    Highlight {
        icon: Icon::Reply,
        badge: "Alt",
        title_en: "Partial Quote & Alt-Peek",
        desc_en: "Highlight any specific part of a message to reply with a Telegram-style partial quote, and hold Alt over any chat in the list to peek inside without opening it or sending read receipts.",
        title_ar: "الاقتباس الجزئي والمعاينة السريعة",
        desc_ar: "حدّد أي جزء من الرسالة للرد عليه باقتباس جزئي مثل تيليجرام، واضغط مع الاستمرار على زر Alt فوق أي محادثة من القائمة لمعاينتها من الخارج بدون فتحها.",
    },
    Highlight {
        icon: Icon::Pencil,
        badge: "Drag",
        title_en: "Image Markup & Native File Drag-Out",
        desc_en: "Draw with pen, highlighter, arrows, or blur/pixelate private regions before sending images; and drag any downloaded document, photo, or video straight out of ZapFast into Desktop, Chrome, or Telegram.",
        title_ar: "تعديل الصور وسحب الملفات للخارج",
        desc_ar: "أدوات رسم بالقلم والهايلايتر وتعتيم (Blur) للأجزاء الحساسة قبل إرسال الصور، وإمكانية سحب أي ملف أو صورة أو فيديو من المحادثة وإفلاته مباشرة في أي برنامج آخر.",
    },
    Highlight {
        icon: Icon::Download,
        badge: "Auto",
        title_en: "Signed Automatic Updates",
        desc_en: "Every future custom build from Hamza Mohsen arrives automatically inside ZapFast with Ed25519 signature verification — one click to update.",
        title_ar: "تحديثات تلقائية موقّعة رقمياً",
        desc_ar: "تصلك كل التحديثات والمميزات الجديدة من إصدار حمزة محسن تلقائياً داخل البرنامج مع التحقق الرقمي بالتوقيع، وتُثبّت بضغطة واحدة.",
    },
];

pub fn width(window_width: f32) -> f32 {
    (window_width - 48.0).clamp(320.0, 680.0)
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let lang_state_id = egui::Id::unique("whats-new-lang-ar");
    let default_ar = app.locale == Locale::Arabic;
    let mut arabic = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(lang_state_id))
        .unwrap_or(default_ar);

    // Header row: Logo + Title + Version pill + [عربي | EN] toggle + Close (X)
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(42.0), egui::Sense::hover());
        theme::mark(ui, logo_rect.center(), 42.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let heading = if arabic {
                "أبرز التحديثات في ZapFast"
            } else {
                "What's New in ZapFast"
            };
            theme::text(ui, heading, theme::bold(19.0), palette.text);
            let badge_text = if arabic {
                format!("v{} · إصدار حمزة محسن", env!("CARGO_PKG_VERSION"))
            } else {
                format!("v{} · Hamza Mohsen Edition", env!("CARGO_PKG_VERSION"))
            };
            Frame::new()
                .fill(palette.accent.gamma_multiply(0.16))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(8, 2))
                .show(ui, |ui| {
                    theme::text(ui, badge_text, theme::semibold(11.5), palette.accent);
                });
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let close_tip = if arabic { "إغلاق" } else { "Close" };
            if theme::icon_button(
                ui,
                Icon::X,
                18.0,
                palette.secondary,
                palette.text,
                close_tip,
            )
            .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
            // Compact [EN | عربي] toggle pill
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(3, 2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if lang_chip(ui, &palette, "EN", !arabic) {
                            arabic = false;
                            ui.ctx()
                                .data_mut(|data| data.insert_temp(lang_state_id, false));
                        }
                        if lang_chip(ui, &palette, "عربي", arabic) {
                            arabic = true;
                            ui.ctx()
                                .data_mut(|data| data.insert_temp(lang_state_id, true));
                        }
                    });
                });
        });
    });

    ui.add_space(6.0);
    let subtitle = if arabic {
        "مرحباً بك! إليك ملخص سريع لكل المميزات والتحسينات المضافة في هذه النسخة:"
    } else {
        "Welcome! Here is a quick overview of all the custom features and upgrades included in this release:"
    };
    widgets::paragraph(
        ui,
        subtitle,
        theme::regular(13.0),
        palette.secondary,
        ui.available_width().max(120.0),
        if arabic { Align::Max } else { Align::Min },
    )
    .show(ui, palette.secondary);

    // One-click full-app language switcher hint when viewing in a different language than app.locale
    if arabic && app.locale != Locale::Arabic {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Settings),
                "تفعيل اللغة العربية للبرنامج بالكامل",
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::SetInterfaceLanguage(Some(Locale::Arabic)));
            }
        });
    } else if !arabic && app.locale == Locale::Arabic {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Settings),
                "Switch entire app to English",
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::SetInterfaceLanguage(Some(Locale::English)));
            }
        });
    }

    ui.add_space(10.0);

    // Scrollable responsive feature card grid (2 columns when wide, 1 when docked/narrow)
    let avail_w = ui.available_width().max(260.0);
    let max_h = (ui.ctx().content_rect().height() - 250.0).clamp(180.0, 440.0);
    let two_cols = avail_w >= 540.0;

    egui::ScrollArea::vertical()
        .id_salt("whats-new-scroll")
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let content_w = ui.available_width().max(240.0);
            if two_cols {
                let gap = 10.0;
                let col_w = ((content_w - gap) * 0.5).floor();
                ui.spacing_mut().item_spacing.y = 10.0;
                for pair in HIGHLIGHTS.chunks(2) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        feature_card(ui, &palette, &pair[0], col_w, arabic);
                        if let Some(second) = pair.get(1) {
                            feature_card(ui, &palette, second, col_w, arabic);
                        }
                    });
                }
            } else {
                ui.spacing_mut().item_spacing.y = 8.0;
                for item in HIGHLIGHTS {
                    feature_card(ui, &palette, item, content_w, arabic);
                }
            }
        });

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(8.0);

    // Footer: credit + GitHub link + primary "Get Started" / "ابدأ الاستخدام" CTA
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let credit = if arabic {
                "تطوير وتخصيص: حمزة محسن"
            } else {
                "Custom edition by Hamza Mohsen"
            };
            theme::text(ui, credit, theme::medium(12.0), palette.secondary);
            if theme::link(
                ui,
                "github.com/hamzaapple/zapfast",
                theme::regular(12.0),
                palette.link,
            )
            .clicked()
            {
                app.actions.push(Action::OpenUrl(
                    "https://github.com/hamzaapple/zapfast".to_owned(),
                ));
            }
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let cta = if arabic {
                "ابدأ الاستخدام"
            } else {
                "Get Started"
            };
            if theme::pill_button(ui, &palette, cta, true).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
}

fn lang_chip(ui: &mut egui::Ui, palette: &Palette, label: &str, active: bool) -> bool {
    let bg = if active {
        palette.accent
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active {
        palette.on_accent
    } else {
        palette.secondary
    };
    let text = fastframe_ui::bidi::label_text(
        ui,
        egui::RichText::new(label)
            .font(theme::semibold(11.5))
            .color(fg),
        egui::TextWrapMode::Extend,
    );
    let galley = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        80.0,
        egui::FontSelection::Default,
    );
    let size = vec2(galley.size().x + 14.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if active {
        bg
    } else if resp.hovered() {
        palette.surface_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn feature_card(ui: &mut egui::Ui, palette: &Palette, item: &Highlight, width: f32, arabic: bool) {
    let inner_w = (width - 24.0).max(120.0);
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_min_height(98.0);
            ui.spacing_mut().item_spacing.y = 6.0;

            let title = if arabic { item.title_ar } else { item.title_en };
            let desc = if arabic { item.desc_ar } else { item.desc_en };

            let layout = if arabic {
                Layout::right_to_left(Align::Center)
            } else {
                Layout::left_to_right(Align::Center)
            };
            ui.allocate_ui_with_layout(vec2(inner_w, 30.0), layout, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (icon_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                ui.painter().circle_filled(
                    icon_rect.center(),
                    15.0,
                    palette.accent.gamma_multiply(0.16),
                );
                theme::paint_icon(ui, item.icon, icon_rect, 15.0, palette.accent);

                Frame::new()
                    .fill(palette.window.gamma_multiply(0.55))
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        theme::text(ui, item.badge, theme::semibold(10.5), palette.accent);
                    });

                theme::text(ui, title, theme::semibold(13.5), palette.text);
            });

            widgets::paragraph(
                ui,
                desc,
                theme::regular(12.2),
                palette.secondary,
                inner_w,
                if arabic { Align::Max } else { Align::Min },
            )
            .show(ui, palette.secondary);
        });
}
