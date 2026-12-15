//! Font picker: one drop-down for text and one for data, each with a
//! sample drawn in the font chosen. A choice applies at once.

use iced::widget::{column, container, pick_list, row, text};
use iced::{Element, Length};

use super::super::fonts::{self, FontChoice, FontKind};
use super::super::message::Message;
use super::super::state::App;
use super::super::theme as style;

const LABEL_WIDTH: f32 = 60.0;

pub(super) fn view(app: &App) -> Element<'_, Message> {
    let picker = |kind: FontKind, caption: &'static str, saved: Option<&str>| {
        let choices = fonts::choices(kind, &app.font_families);
        let current = fonts::selected(kind, saved, &choices);
        row![
            container(style::label(caption)).width(LABEL_WIDTH),
            pick_list(choices, Some(current), move |choice: FontChoice| {
                Message::FontPicked(kind, choice)
            })
            .text_size(13)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center)
    };
    let sample = |content: Element<'static, Message>| {
        container(content)
            .padding([8, 10])
            .width(Length::Fill)
            .style(style::field_style)
    };

    let body = column![
        picker(FontKind::Text, "TEXT", app.font_text.as_deref()),
        sample(text("Labels, buttons and messages: Logbook, QSL, Upload to LoTW").size(13).into()),
        picker(FontKind::Data, "DATA", app.font_data.as_deref()),
        sample(
            column![
                text("W1AW  K0OIL  DL1I0O  JA8Q/1").size(style::ROW_TEXT).font(style::MONO_BOLD),
                text("14.074.00  7.005.25  0O 1lI  599").size(style::ROW_TEXT).font(style::MONO),
            ]
            .spacing(4)
            .into()
        ),
        text(
            "Only fixed-width fonts are offered for data. Tables are sized for the built-in \
             font, so another may leave a column a little wide or narrow.",
        )
        .size(12)
        .style(style::muted),
    ]
    .spacing(12);

    super::frame("Fonts", body.into(), None, 460.0, None)
}
