//! Visual language shared by every view: the application theme, the
//! monospace font used for tabular data, and the small set of container /
//! button / text styles the panes are built from.
//!
//! Views should reach for these helpers rather than hard-coding colours so
//! the whole app can be re-skinned from this one file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

use iced::theme::Palette;
use iced::theme::palette::{Extended, Pair};
use iced::widget::{Row, Space, Text, button, container, mouse_area, text};
use iced::{Border, Color, Element, Font, Length, Theme};
use theme_data::{
    Accents, DUOS, LOOKS, Look, contrast, dark, distinct_hues, is_yaml, legible, mix, theme_files,
    title_case,
};

use super::columns::Col;
use super::message::Message;

/// Font for anything columnar or numeric: callsigns, frequencies, tables.
pub(super) const MONO: Font = Font::MONOSPACE;
/// Callsigns and frequencies: the things an operator hunts for.
pub(super) const MONO_BOLD: Font = Font {
    weight: iced::font::Weight::Bold,
    ..Font::MONOSPACE
};

/// Body size for table rows and dense readouts.
pub(super) const ROW_TEXT: f32 = 13.0;
/// Size for field labels, column headers and hints.
pub(super) const LABEL_TEXT: f32 = 11.0;

mod spec;

pub(super) use spec::{EDGE_MAX, Role, Spec};
pub(super) use theme_data::{from_hsl, ink_on, to_hex, to_hsl};

/// Everything a theme defines. iced's own [`Palette`] has six of these;
/// the rest are the surface shades and the extra hues that give a scheme
/// its character. The same twelve colours as a [`theme_data::Scheme`], in
/// iced's colour type and with slogger's use of them attached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Scheme {
    pub(super) background: Color,
    /// One step off the background: title bars, hovered rows, the status
    /// strip.
    pub(super) surface: Color,
    /// Two steps off: borders and the active tab.
    pub(super) line: Color,
    /// De-emphasised text.
    pub(super) muted: Color,
    pub(super) text: Color,
    pub(super) accent: Color,
    pub(super) green: Color,
    pub(super) yellow: Color,
    pub(super) red: Color,
    pub(super) cyan: Color,
    pub(super) magenta: Color,
    pub(super) orange: Color,
}

impl Scheme {
    /// In the order of the fields above.
    const fn from_hex(c: [u32; 12]) -> Self {
        Scheme {
            background: rgb(c[0]),
            surface: rgb(c[1]),
            line: rgb(c[2]),
            muted: rgb(c[3]),
            text: rgb(c[4]),
            accent: rgb(c[5]),
            green: rgb(c[6]),
            yellow: rgb(c[7]),
            red: rgb(c[8]),
            cyan: rgb(c[9]),
            magenta: rgb(c[10]),
            orange: rgb(c[11]),
        }
    }

    /// Fills in what a six-colour palette leaves out by blending the
    /// colours it does have.
    fn from_palette(p: Palette) -> Self {
        theme_data::Scheme::from_six(p.background.into(), p.text.into(), accents_of(p)).into()
    }

    /// The status colours double as text (a needed spot, a poor band), so
    /// they are nudged until they can be read on the background.
    fn palette(&self) -> Palette {
        let on = |c| legible(c, self.background, 3.0);
        Palette {
            background: self.background,
            text: self.text,
            primary: on(self.accent),
            success: on(self.green),
            warning: on(self.yellow),
            danger: on(self.red),
        }
    }

    /// The colours table text is drawn in, each made readable on this
    /// scheme's background.
    fn hues(&self) -> Hues {
        self.hues_from(&[self.orange, self.cyan, self.magenta, self.accent])
    }

    /// [`Scheme::hues`], with callsigns, frequencies, bands and modes
    /// coloured from `spare` in that order.
    ///
    /// A kind of data is only worth colouring if the colour says which
    /// kind it is, so a hue too close to one already taken is passed
    /// over and one is made in its place. Where a scheme has no colour
    /// to give, bands and modes stay in the text colour.
    fn hues_from(&self, spare: &[Color]) -> Hues {
        let on = |c| legible(c, self.background, 4.5);
        let picked = distinct_hues(
            4,
            spare,
            &DATA_HUES,
            &[],
            self.accent,
            dark(self.background),
        );
        let pick = |i: usize, fallback: Color| on(picked.get(i).copied().unwrap_or(fallback));
        let pane = self.surface;
        Hues {
            muted: on(self.muted),
            call: pick(0, self.orange),
            freq: pick(1, self.cyan),
            band: pick(2, self.text),
            mode: pick(3, self.text),
            strip: strip_of(pane, self.accent, self.text, legible(self.muted, self.background, 4.5)),
            select: mix(self.background, self.accent, 0.25),
            select_text: None,
            hover: self.surface,
            control: self.surface,
            edge: 1.0,
            status: StatusLook::Cell,
            zebra: false,
            bar: self.accent,
            bar_text: ink_on(self.accent),
            rig: self.accent,
            rig_text: ink_on(self.accent),
            pane: self.surface,
            chrome: mix(self.background, Color::BLACK, if dark(self.background) { 0.3 } else { 0.22 }),
            button: self.line,
            button_text: self.text,
            good: self.green,
            warn: self.yellow,
            bad: self.red,
        }
    }

    /// Builds the iced theme: iced derives its shades from the palette,
    /// then the scheme's own surfaces replace the blended ones.
    fn theme(&self, name: impl Into<String>) -> Theme {
        self.theme_with(name, self.hues())
    }

    /// [`Scheme::theme`], with table text in `hues` rather than the
    /// scheme's usual choice.
    fn theme_with(&self, name: impl Into<String>, hues: Hues) -> Theme {
        let name = name.into();
        if let Ok(mut registry) = HUES.write() {
            registry.insert(name.clone(), hues);
        }
        // A highlighted row that inverts (white on a navy bar, say) is
        // drawn in a twin of the theme whose text is all one colour.
        if let Some(ink) = hues.select_text {
            let twin_name = format!("{name} (selected row)");
            let twin_hues = Hues {
                muted: ink,
                call: ink,
                freq: ink,
                band: ink,
                mode: ink,
                ..hues
            };
            let twin = Scheme { text: ink, muted: ink, background: hues.select, ..*self };
            if let (Ok(mut registry), Ok(mut twins)) = (HUES.write(), SELECTED.write()) {
                registry.insert(twin_name.clone(), twin_hues);
                twins.insert(name.clone(), twin.build(twin_name, twin_hues));
            }
        }
        self.build(name, hues)
    }

    fn build(&self, name: String, hues: Hues) -> Theme {
        let scheme = *self;
        Theme::custom_with_fn(name, self.palette(), move |palette| {
            let mut ext = Extended::generate(palette);
            // Drop-downs and scrollbar rails take the weak shade.
            ext.background.weak = Pair::new(hues.control, scheme.text);
            ext.background.strong = Pair::new(scheme.line, scheme.text);
            ext
        })
    }
}

impl From<theme_data::Scheme> for Scheme {
    fn from(s: theme_data::Scheme) -> Self {
        Scheme {
            background: s.background.into(),
            surface: s.surface.into(),
            line: s.line.into(),
            muted: s.muted.into(),
            text: s.text.into(),
            accent: s.accent.into(),
            green: s.green.into(),
            yellow: s.yellow.into(),
            red: s.red.into(),
            cyan: s.cyan.into(),
            magenta: s.magenta.into(),
            orange: s.orange.into(),
        }
    }
}

/// A palette's accent and status colours, as the palette readers take
/// them.
fn accents_of(p: Palette) -> Accents {
    Accents {
        accent: p.primary.into(),
        green: p.success.into(),
        yellow: p.warning.into(),
        red: p.danger.into(),
    }
}

/// The hues made for callsigns, frequencies, bands and modes, in that
/// order, when a palette has none of its own to tell them apart with:
/// slogger's own orange, cyan, magenta and blue, then a green.
const DATA_HUES: [f32; 5] = [28.0, 185.0, 300.0, 225.0, 150.0];

/// The bottom bar's ground: the pane, leaning to the accent as far as
/// the text and dim text on it stay easy to read.
fn strip_of(pane: Color, accent: Color, text: Color, muted: Color) -> Color {
    [0.16, 0.12, 0.08, 0.04]
        .into_iter()
        .map(|tint| mix(pane, accent, tint))
        .find(|&strip| contrast(text, strip) >= 4.6 && contrast(muted, strip) >= 3.0)
        .unwrap_or(pane)
}

/// Text colours for the kinds of data the tables show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hues {
    pub(super) muted: Color,
    pub(super) call: Color,
    pub(super) freq: Color,
    pub(super) band: Color,
    pub(super) mode: Color,
    /// Behind a highlighted table row. The data colours above have to
    /// stay readable on it.
    pub(super) select: Color,
    /// Set when a highlighted row inverts: every cell on it is drawn in
    /// this one colour.
    pub(super) select_text: Option<Color>,
    /// Behind a row under the pointer.
    pub(super) hover: Color,
    /// The face of a drop-down.
    pub(super) control: Color,
    /// Border width around panes, tables and buttons.
    pub(super) edge: f32,
    /// How a status (a needed spot, a band rating) is shown.
    pub(super) status: StatusLook,
    /// Whether every other table row is shaded.
    pub(super) zebra: bool,
    /// A title bar or the active tab, and the text on it.
    pub(super) bar: Color,
    pub(super) bar_text: Color,
    /// The active radio in the Station pane, when there is more than
    /// one, and everything written on it.
    pub(super) rig: Color,
    pub(super) rig_text: Color,
    /// The window frame: what shows around and between the panes.
    pub(super) chrome: Color,
    /// The body of a pane or panel. Tables and entry fields inside it sit
    /// on the theme's background, a third tone.
    pub(super) pane: Color,
    /// The bottom bar.
    pub(super) strip: Color,
    /// A push button's face, and the text on it.
    pub(super) button: Color,
    pub(super) button_text: Color,
    /// Fills for status cells: something wanted, a caution, a problem.
    pub(super) good: Color,
    pub(super) warn: Color,
    pub(super) bad: Color,
}

/// How a theme shows a status. Every shipped theme fills a cell; a
/// theme of the user's own can choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusLook {
    /// A cell filled with the status colour.
    Cell,
    /// Bold text in the status colour.
    Text,
    /// The whole table row tinted with the status colour.
    Row,
}

/// The hues of every scheme-built theme, by theme name. An iced `Theme`
/// has no room for them, and the style functions only get the theme.
static HUES: LazyLock<RwLock<HashMap<String, Hues>>> = LazyLock::new(Default::default);

/// For each theme whose highlighted rows invert, the twin theme those
/// rows are drawn in, by theme name.
static SELECTED: LazyLock<RwLock<HashMap<String, Theme>>> = LazyLock::new(Default::default);

/// The theme a highlighted row's cells are drawn in, if `theme` inverts
/// them.
fn selected_row_theme(theme: &Theme) -> Option<Theme> {
    SELECTED.read().ok()?.get(&theme.to_string()).cloned()
}

/// The data hues that go with a theme. Themes not built from a [`Scheme`]
/// (iced's built-ins) get hues blended from their palette.
pub(super) fn hues(theme: &Theme) -> Hues {
    HUES.read()
        .ok()
        .and_then(|hues| hues.get(&theme.to_string()).copied())
        // A six-colour palette's other hues are blends of its six, too
        // muddy to tell data apart by, so they are made instead.
        .unwrap_or_else(|| Scheme::from_palette(theme.palette()).hues_from(&[]))
}

const fn rgb(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// slogger's original theme: a low-glare dark palette suited to a shack
/// at night.
const SLOGGER: Scheme = Scheme::from_hex([
    0x15181d, 0x1f242b, 0x39404a, 0x8a929d, 0xd5dae1, 0x4f9fe8,
    0x58c27d, 0xe8a33d, 0xe5604f, 0x4fc3c9, 0xb48ae0, 0xe88a4a,
]);

pub(super) fn app_theme() -> Theme {
    SLOGGER.theme("slogger")
}

/// A designed theme ([`Look`], from the theme-data crate) as slogger
/// draws it.
fn look_theme(look: &Look) -> Theme {
    Scheme::from(look.scheme()).theme_with(look.name, look_hues(look))
}

/// The hues exactly as chosen: nothing is nudged, and bands and modes
/// stay in the text colour.
fn look_hues(look: &Look) -> Hues {
    Hues {
        muted: rgb(look.muted),
        call: rgb(look.call),
        freq: rgb(look.freq),
        band: rgb(look.text),
        mode: rgb(look.text),
        select: rgb(look.select),
        select_text: look.select_text.map(rgb),
        hover: rgb(look.surface),
        control: rgb(look.button),
        edge: look.edge,
        status: StatusLook::Cell,
        zebra: false,
        bar: rgb(look.bar),
        bar_text: rgb(look.bar_text),
        rig: rgb(look.bar),
        rig_text: rgb(look.bar_text),
        chrome: rgb(look.chrome),
        pane: rgb(look.pane),
        strip: rgb(look.pane),
        button: rgb(look.button),
        button_text: rgb(look.text),
        good: rgb(look.green),
        warn: rgb(look.amber),
        bad: rgb(look.red),
    }
}

fn designed() -> impl Iterator<Item = Theme> {
    LOOKS.iter().map(look_theme)
}

/// The theme used until one is chosen, and when the saved choice no
/// longer exists.
pub(super) fn default_theme() -> Theme {
    duos().find(|theme| theme.to_string() == DEFAULT_THEME).unwrap_or_else(app_theme)
}

const DEFAULT_THEME: &str = "Fog & Blue";

fn duos() -> impl Iterator<Item = Theme> {
    DUOS.iter().map(look_theme)
}

/// Themes from the palettes slogger shares with clogger.
fn schemes(
    palettes: impl Iterator<Item = (&'static str, theme_data::Scheme)>,
) -> impl Iterator<Item = Theme> {
    palettes.map(|(name, scheme)| Scheme::from(scheme).theme(name))
}

/// Where a picker theme comes from. The picker groups its tiles by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeSource {
    /// Designed for slogger.
    Slogger,
    /// A theme or palette file in `~/.config/slogger/themes/`.
    Custom,
    /// A scheme from elsewhere, shipped with slogger.
    Bundled,
    /// A palette from the Omarchy community theme list, shipped with
    /// slogger.
    Community,
    /// Built on a primary and a secondary colour.
    Duo,
    /// One of iced's built-in themes.
    BuiltIn,
}

impl ThemeSource {
    /// Picker sections, in the order they are shown.
    pub(super) const ALL: [ThemeSource; 6] = [
        ThemeSource::Duo,
        ThemeSource::Slogger,
        ThemeSource::Custom,
        ThemeSource::Bundled,
        ThemeSource::Community,
        ThemeSource::BuiltIn,
    ];

    /// Section heading in the picker.
    pub(super) fn title(self) -> &'static str {
        match self {
            ThemeSource::Duo => "ONE COLOUR FOR STRUCTURE, ONE FOR THE SELECTION",
            ThemeSource::Slogger => "SLOGGER",
            ThemeSource::Custom => "YOUR THEMES",
            ThemeSource::Bundled => "COLLECTION",
            ThemeSource::Community => "OMARCHY COMMUNITY",
            ThemeSource::BuiltIn => "CLASSICS",
        }
    }
}

/// One theme the picker offers.
#[derive(Debug, Clone)]
pub(super) struct ThemeEntry {
    pub(super) source: ThemeSource,
    pub(super) theme: Theme,
    /// The full theme file this came from, if it is one the editor can
    /// change in place.
    pub(super) file: Option<PathBuf>,
}

/// Every theme the picker offers: the ones designed for slogger, palette
/// files from `~/.config/slogger/themes/`, the bundled collection, then
/// iced's built-ins. Reads the themes directory, so call it when the list
/// is needed afresh rather than on every frame.
#[cfg(test)]
pub(super) fn all_themes() -> Vec<ThemeEntry> {
    load_themes().0
}

/// [`all_themes`], with a note for each theme file (or entry in one)
/// that could not be used.
pub(super) fn load_themes() -> (Vec<ThemeEntry>, Vec<String>) {
    load_from(themes_dir().as_deref())
}

/// Where the user's theme files live.
pub(super) fn themes_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("slogger").join("themes"))
}

/// The theme the editor panel itself is drawn in, so it stays readable
/// whatever is being done to the theme under edit.
pub(super) fn editor_theme() -> Theme {
    duos().find(|theme| theme.to_string() == "Paper & Blue").unwrap_or_else(app_theme)
}

#[cfg(test)]
fn themes_from(custom: Option<&Path>) -> Vec<ThemeEntry> {
    load_from(custom).0
}

fn load_from(custom: Option<&Path>) -> (Vec<ThemeEntry>, Vec<String>) {
    let entry = |source| move |theme| ThemeEntry { source, theme, file: None };
    let mut problems = vec![];
    // Families first, three strengths to a picker row; the original
    // theme closes the last row.
    let mut entries: Vec<ThemeEntry> = designed()
        .chain(std::iter::once(app_theme()))
        .map(entry(ThemeSource::Slogger))
        .chain(duos().map(entry(ThemeSource::Duo)))
        .collect();
    let bundled: Vec<ThemeEntry> = schemes(theme_data::bundled())
        .map(entry(ThemeSource::Bundled))
        .chain(schemes(theme_data::community()).map(entry(ThemeSource::Community)))
        .collect();
    let built_in = Theme::ALL.iter().cloned().map(entry(ThemeSource::BuiltIn));

    // Names identify themes in the layout file, so each must be unique.
    // The fixed themes claim theirs first so a saved choice keeps meaning
    // the same theme whatever files appear later.
    let mut names: HashSet<String> = entries
        .iter()
        .chain(&bundled)
        .map(|e| e.theme.to_string())
        .chain(Theme::ALL.iter().map(|t| t.to_string()))
        .collect();

    for (stem, path) in custom.map(theme_files).unwrap_or_default() {
        let shown = path.file_name().and_then(|f| f.to_str()).unwrap_or(&stem).to_owned();
        let mut problem = |what: String| {
            tracing::warn!(path = %path.display(), "theme file: {what}");
            problems.push(format!("theme file {shown}: {what}"));
        };
        let (name, parsed) = match read_theme_file(&path, &stem) {
            Ok((name, parsed, notes)) => {
                notes.into_iter().for_each(&mut problem);
                (name, parsed)
            }
            Err(why) => {
                problem(format!("skipped, {why}"));
                continue;
            }
        };
        let name = if names.insert(name.clone()) {
            name
        } else {
            let tagged = format!("{name} (custom)");
            if !names.insert(tagged.clone()) {
                problem(format!("skipped, there is already a theme named {name}"));
                continue;
            }
            tagged
        };
        let (theme, file) = match parsed {
            Parsed::Palette(scheme) => (scheme.theme(name), None),
            Parsed::Full(spec) => (spec.theme_named(name), Some(path.clone())),
        };
        entries.push(ThemeEntry { source: ThemeSource::Custom, theme, file });
    }
    entries.extend(bundled);
    entries.extend(built_in);
    (entries, problems)
}

enum Parsed {
    /// A handful of colours; slogger decides where they go.
    Palette(Scheme),
    /// Every colour and option.
    Full(Box<Spec>),
}

/// Reads one theme file: its name, what it holds, and a note for each
/// entry that could not be used. `Err` says why the file is no theme.
fn read_theme_file(path: &Path, stem: &str) -> Result<(String, Parsed, Vec<String>), String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("could not be read ({e})"))?;
    if is_yaml(path) {
        let (name, scheme) = parse_base16(&src, stem)
            .ok_or("it has no base00 and base05 colours")?;
        return Ok((name, Parsed::Palette(scheme), vec![]));
    }
    let table: toml::Table = src
        .parse()
        .map_err(|e: toml::de::Error| format!("it is not valid TOML ({})", e.message()))?;
    if spec::is_spec(&table) {
        let (spec, notes) = Spec::from_table(&table, stem)?;
        return Ok((spec.name.clone(), Parsed::Full(Box::new(spec)), notes));
    }
    let (name, scheme) = parse_palette(&table, stem)
        .ok_or("it has no background and foreground colours")?;
    Ok((name, Parsed::Palette(scheme), vec![]))
}

/// The accent and status colours a theme file gets when it names none:
/// slogger's own.
fn fallback() -> Accents {
    accents_of(SLOGGER.palette())
}

/// Builds a scheme from whichever of its colours a file supplies.
/// `get` looks a colour up by [`Scheme`] field name. The background and
/// text are required; the accent and status colours fall back to
/// slogger's own, and the rest are blended from those.
fn scheme_from(get: impl Fn(&str) -> Option<Color>) -> Option<Scheme> {
    theme_data::Scheme::from_lookup(|field| get(field).map(Into::into), &fallback()).map(Into::into)
}

/// A Base16 scheme file, read by [`theme_data::parse_base16`].
fn parse_base16(src: &str, stem: &str) -> Option<(String, Scheme)> {
    let (name, scheme) = theme_data::parse_base16(src, stem, &fallback())?;
    Some((name, scheme.into()))
}

/// A palette file, read by [`theme_data::parse_palette`].
fn parse_palette(table: &toml::Table, stem: &str) -> Option<(String, Scheme)> {
    let (name, scheme) = theme_data::parse_palette(table, stem, &fallback())?;
    Some((name, scheme.into()))
}

/// `#rrggbb` (the `#` is optional) to a colour.
fn parse_hex(s: &str) -> Option<Color> {
    theme_data::parse_hex(s).map(Into::into)
}

/// Looks a theme up by the name the picker shows (and the layout file
/// stores).
pub(super) fn theme_by_name(themes: &[ThemeEntry], name: &str) -> Option<Theme> {
    themes
        .iter()
        .find(|entry| entry.theme.to_string() == name)
        .map(|entry| entry.theme.clone())
}

pub(super) const FONT_SCALE_MIN: f32 = 0.6;
pub(super) const FONT_SCALE_MAX: f32 = 2.0;
pub(super) const FONT_SCALE_STEP: f32 = 0.1;

// ---- text styles ----

/// De-emphasised text: labels, headers, already-worked rows.
pub(super) fn muted(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(hues(theme).muted),
    }
}

/// A callsign.
pub(super) fn call(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(hues(theme).call),
    }
}

/// A frequency.
pub(super) fn freq(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(hues(theme).freq),
    }
}

/// A band.
pub(super) fn band(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(hues(theme).band),
    }
}

/// A mode.
pub(super) fn mode(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(hues(theme).mode),
    }
}

/// A small muted label (field captions, column headers, hints).
pub(super) fn label<'a>(s: impl text::IntoFragment<'a>) -> Text<'a> {
    text(s).size(LABEL_TEXT).style(muted)
}

// ---- tables ----

/// One fixed-width monospace table cell. Never wraps, so every row keeps
/// the same height regardless of content.
pub(super) fn cell<'a>(s: impl text::IntoFragment<'a>, width: f32) -> Text<'a> {
    text(s)
        .size(ROW_TEXT)
        .font(MONO)
        .width(Length::Fixed(width))
        .wrapping(text::Wrapping::None)
}

/// A right-aligned [`cell`], for numeric columns.
pub(super) fn cell_right<'a>(s: impl text::IntoFragment<'a>, width: f32) -> Text<'a> {
    cell(s, width).align_x(text::Alignment::Right)
}

/// The last, stretchy column of a table. Clipped rather than wrapped.
pub(super) fn cell_fill<'a>(s: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    container(
        text(s)
            .size(ROW_TEXT)
            .font(MONO)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true)
    .into()
}

const ROW_PADDING: [u16; 2] = [2, 6];
const CELL_SPACING: f32 = 10.0;

/// A table header: same geometry as [`table_row`] so columns line up.
pub(super) fn table_header<'a>(cells: Row<'a, Message>) -> Element<'a, Message> {
    container(cells.spacing(CELL_SPACING))
        .padding(ROW_PADDING)
        .width(Length::Fill)
        .style(|theme: &Theme| container::Style {
            text_color: Some(hues(theme).muted),
            ..container::Style::default()
        })
        .into()
}

/// A table header whose columns can be dragged wider or narrower. Each
/// cell comes with the column it heads; the divider after it resizes
/// that column, and a double-click there restores its default width.
/// Cells with no column (the last, stretchy one) get no divider.
///
/// Lines up with [`table_row`]: a divider is as wide as the gap between
/// a row's cells.
pub(super) fn table_header_resizable<'a>(
    cells: Vec<(Element<'a, Message>, Option<Col>)>,
) -> Element<'a, Message> {
    let last = cells.len().saturating_sub(1);
    let mut header = Row::new().align_y(iced::Alignment::Center);
    for (index, (cell, col)) in cells.into_iter().enumerate() {
        header = header.push(clip(cell));
        if index < last {
            header = header.push(match col {
                Some(col) => divider(col),
                None => Space::new().width(CELL_SPACING).into(),
            });
        }
    }
    container(header)
        .padding(ROW_PADDING)
        .width(Length::Fill)
        .style(|theme: &Theme| container::Style {
            text_color: Some(hues(theme).muted),
            ..container::Style::default()
        })
        .into()
}

/// The draggable divider at a column's right edge: a hairline in the
/// middle of the gap, with the whole gap as its handle.
fn divider<'a>(col: Col) -> Element<'a, Message> {
    // As tall as a line of header text.
    let height = ROW_TEXT * 1.3;
    let line = container(Space::new().width(1).height(height)).style(|theme: &Theme| {
        container::Style {
            background: Some(theme.extended_palette().background.strong.color.into()),
            ..container::Style::default()
        }
    });
    mouse_area(
        container(line)
            .width(CELL_SPACING)
            .align_x(iced::alignment::Horizontal::Center),
    )
    .on_press(Message::ColumnDragStarted(col))
    .on_double_click(Message::ColumnReset(col))
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}

/// Keeps a cell's text inside the cell. Text does not clip itself, so a
/// column dragged narrower than its content would otherwise spill over
/// the next one.
pub(super) fn clip<'a>(cell: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(cell).clip(true).into()
}

/// A row of table cells, each clipped to its column.
macro_rules! cells {
    ($($cell:expr),* $(,)?) => {
        iced::widget::row![$($crate::app::theme::clip($cell)),*]
    };
}
pub(super) use cells;

/// A clickable table row. `highlighted` rows get a persistent background
/// (the QSO being edited, a spot matching the award target).
pub(super) fn table_row<'a>(
    theme: &Theme,
    cells: Row<'a, Message>,
    on_press: Message,
    highlighted: bool,
) -> Element<'a, Message> {
    table_row_at(theme, cells, on_press, highlighted, 0, None)
}

/// [`table_row`] for row number `index` (alternate rows are shaded in
/// themes that stripe their tables), with the status the row stands for
/// (themes that colour whole rows by status use it).
pub(super) fn table_row_at<'a>(
    theme: &Theme,
    cells: Row<'a, Message>,
    on_press: Message,
    highlighted: bool,
    index: usize,
    tone: Option<Tone>,
) -> Element<'a, Message> {
    let cells = cells.spacing(CELL_SPACING);
    let cells: Element<'a, Message> = match selected_row_theme(theme) {
        // Unstyled text takes its colour from above the row, so the twin
        // has to supply its own.
        Some(twin) if highlighted => iced::widget::themer(Some(twin), cells)
            .text_color(|twin: &Theme| twin.palette().text)
            .into(),
        _ => cells.into(),
    };
    button(cells)
        .padding(ROW_PADDING)
        .width(Length::Fill)
        .on_press(on_press)
        .style(move |theme: &Theme, status| {
            let hues = hues(theme);
            let ground = theme.palette().background;
            let background = if highlighted {
                Some(hues.select.into())
            } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                Some(hues.hover.into())
            } else if let (StatusLook::Row, Some(tone)) = (hues.status, tone) {
                Some(mix(ground, tone.fill(theme), 0.3).into())
            } else if hues.zebra && index % 2 == 1 {
                Some(mix(ground, theme.palette().text, 0.06).into())
            } else {
                None
            };
            button::Style {
                background,
                text_color: theme.palette().text,
                border: Border {
                    radius: 3.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// A table row with nothing to click: same geometry as [`table_header`]
/// and [`table_row`] so the columns line up.
pub(super) fn table_line<'a>(cells: Row<'a, Message>) -> Element<'a, Message> {
    container(cells.spacing(CELL_SPACING))
        .padding(ROW_PADDING)
        .width(Length::Fill)
        .into()
}

// ---- containers ----

/// Pane title bar: set off from the body so the drag handle reads.
pub(super) fn title_bar_style(theme: &Theme) -> container::Style {
    let hues = hues(theme);
    container::Style {
        background: Some(hues.bar.into()),
        text_color: Some(hues.bar_text),
        border: Border {
            radius: iced::border::top(4.0),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// A floating panel: opaque (panels can overlap) with a border strong
/// enough to separate it from whatever it sits on.
pub(super) fn panel_style(theme: &Theme) -> container::Style {
    let ext = theme.extended_palette();
    container::Style {
        text_color: Some(theme.palette().text),
        background: Some(hues(theme).pane.into()),
        border: Border {
            color: ext.background.strong.color,
            width: hues(theme).edge,
            radius: 4.0.into(),
        },
        shadow: iced::Shadow {
            color: Color { a: 0.35, ..Color::BLACK },
            offset: iced::Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        ..container::Style::default()
    }
}

/// The window frame, and the canvas the floating panels sit on: a tone
/// of its own, so the panes holding data stand out from it.
pub(super) fn canvas_style(theme: &Theme) -> container::Style {
    let hues = hues(theme);
    container::Style {
        background: Some(hues.chrome.into()),
        text_color: Some(ink_toward(theme.palette().text, hues.chrome)),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// The bottom status bar: a band across the foot of the window, with
/// no frame of its own. Its ground leans from the pane's towards the
/// accent, so the bar reads as part of the window and not as one more
/// pane.
pub(super) fn strip_style(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(theme.palette().text),
        background: Some(hues(theme).strip.into()),
        ..container::Style::default()
    }
}

/// The one-pixel line that parts the bottom bar from the panels above.
pub(super) fn hairline_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.extended_palette().background.strong.color.into()),
        ..container::Style::default()
    }
}

/// The ground tables sit on inside a pane: the theme's background, edged
/// so it reads as set into the pane.
pub(super) fn field_style(theme: &Theme) -> container::Style {
    let ext = theme.extended_palette();
    container::Style {
        background: Some(ext.background.base.color.into()),
        text_color: Some(theme.palette().text),
        border: Border {
            color: ext.background.strong.color,
            width: hues(theme).edge,
            radius: 2.0.into(),
        },
        ..container::Style::default()
    }
}

/// Sets a table (or any block of data) into its pane on [`field_style`].
pub(super) fn grid<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(2)
        .width(Length::Fill)
        .style(field_style)
        .into()
}

/// What a filled status cell says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    /// Something wanted: a needed spot, an open band.
    Good,
    Warn,
    Bad,
}

impl Tone {
    pub(super) fn fill(self, theme: &Theme) -> Color {
        let hues = hues(theme);
        match self {
            Tone::Good => hues.good,
            Tone::Warn => hues.warn,
            Tone::Bad => hues.bad,
        }
    }
}

/// Text in a status colour, adjusted to stay readable on the theme's
/// background.
pub(super) fn tone_text(tone: Tone, theme: &Theme) -> text::Style {
    text::Style {
        color: Some(legible(tone.fill(theme), theme.palette().background, 4.5)),
    }
}

/// A table cell filled with a status colour, the same size as a
/// [`cell`] of that width so the columns still line up.
pub(super) fn filled_cell<'a>(
    s: impl text::IntoFragment<'a>,
    width: f32,
    tone: Tone,
) -> Element<'a, Message> {
    container(
        text(s)
            .size(ROW_TEXT)
            .font(MONO_BOLD)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(width))
    .align_x(iced::alignment::Horizontal::Center)
    .clip(true)
    .style(move |theme: &Theme| {
        let fill = tone.fill(theme);
        match hues(theme).status {
            StatusLook::Cell => container::Style {
                background: Some(fill.into()),
                text_color: Some(ink_on(fill)),
                ..container::Style::default()
            },
            // Coloured text, made readable on the table's ground.
            StatusLook::Text => container::Style {
                text_color: Some(legible(fill, theme.palette().background, 4.5)),
                ..container::Style::default()
            },
            // Where a whole row carries the colour the caller draws a
            // plain cell instead, so anything arriving here is a status
            // outside a row (a band rating) and is filled as usual.
            StatusLook::Row => container::Style {
                background: Some(fill.into()),
                text_color: Some(ink_on(fill)),
                ..container::Style::default()
            },
        }
    })
    .into()
}

/// A [`badge`] in a status colour.
pub(super) fn tone_badge<'a>(s: impl text::IntoFragment<'a>, tone: Tone) -> Element<'a, Message> {
    container(text(s).size(12).font(MONO_BOLD))
        .padding([1, 6])
        .style(move |theme: &Theme| {
            let fill = tone.fill(theme);
            container::Style {
                background: Some(fill.into()),
                text_color: Some(ink_on(fill)),
                border: Border {
                    radius: 3.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }
        })
        .into()
}

/// A table cell naming what kind of thing a row is ("POTA"), the same
/// size as a [`cell`] of that width. Filled with the theme's primary
/// colour rather than a status colour: it names, it doesn't judge.
pub(super) fn tag_cell<'a>(s: impl text::IntoFragment<'a>, width: f32) -> Element<'a, Message> {
    container(
        text(s)
            .size(ROW_TEXT)
            .font(MONO_BOLD)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(width))
    .align_x(iced::alignment::Horizontal::Center)
    .clip(true)
    .style(move |theme: &Theme| {
        let fill = theme.palette().primary;
        container::Style {
            background: Some(fill.into()),
            text_color: Some(ink_on(fill)),
            ..container::Style::default()
        }
    })
    .into()
}

/// An ordinary push button: a solid face with a border, not a wash of
/// the background.
pub(super) fn push_button(theme: &Theme, status: button::Status) -> button::Style {
    let hues = hues(theme);
    let edge = theme.extended_palette().background.strong.color;
    let toward = ink_on(hues.button);
    let (face, text_color) = match status {
        button::Status::Active => (hues.button, hues.button_text),
        button::Status::Hovered => (mix(hues.button, toward, 0.12), hues.button_text),
        button::Status::Pressed => (mix(hues.button, toward, 0.22), hues.button_text),
        button::Status::Disabled => (hues.button, mix(hues.button, hues.button_text, 0.55)),
    };
    button::Style {
        background: Some(face.into()),
        text_color,
        border: Border {
            color: mix(edge, toward, 0.25),
            width: hues.edge,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    }
}

/// `color` if it can be read on `ground`, otherwise black or white.
fn ink_toward(color: Color, ground: Color) -> Color {
    if contrast(color, ground) >= 4.5 { color } else { ink_on(ground) }
}

/// A text-only button sitting on a title bar.
pub(super) fn bar_button(theme: &Theme, status: button::Status) -> button::Style {
    let color = hues(theme).bar_text;
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        text_color: if hovered { color } else { Color { a: 0.75, ..color } },
        ..button::Style::default()
    }
}

/// A tab or toggle sitting on a pane: solid when active, plain text
/// otherwise.
pub(super) fn tab_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        let hues = hues(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let text = theme.palette().text;
        button::Style {
            background: if active {
                Some(hues.bar.into())
            } else if hovered {
                Some(hues.button.into())
            } else {
                None
            },
            text_color: if active {
                hues.bar_text
            } else if hovered {
                hues.button_text
            } else {
                Color { a: 0.8, ..text }
            },
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    }
}

/// One radio's block in the Station pane, where it is a button that
/// makes that radio the active one.
pub(super) fn rig_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        let hues = hues(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: if active {
                Some(hues.rig.into())
            } else if hovered {
                Some(hues.hover.into())
            } else {
                None
            },
            text_color: if active { hues.rig_text } else { theme.palette().text },
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    }
}

/// Formats a frequency the way a rig display does: `14.074.00`
/// (MHz . kHz . tens-of-Hz).
pub(super) fn format_rig_freq(hz: u64) -> String {
    format!(
        "{}.{:03}.{:02}",
        hz / 1_000_000,
        (hz / 1_000) % 1_000,
        (hz / 10) % 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette_of(src: &str, stem: &str) -> Option<(String, Scheme)> {
        parse_palette(&src.parse().ok()?, stem)
    }

    const JADE: &str = r##"
mode = "dark"
accent = "#509475"
background = "#111c18"
foreground = "#C1C497"
selection = "#32473B"
red = "#FF5345"
yellow = "#459451"
green = "#549e6a"
cyan = "#2DD5B7"
"##;

    /// The readers themselves are tested in `theme-data`; this is what
    /// slogger adds to them.
    #[test]
    fn a_theme_file_that_names_no_accent_gets_sloggers() {
        let (name, scheme) =
            palette_of("name = \"Mine\"\nbackground = \"000000\"\nforeground = \"#ffffff\"", "x")
                .unwrap();
        assert_eq!(name, "Mine");
        assert_eq!(scheme.accent, SLOGGER.palette().primary);
        assert_eq!(palette_of(JADE, "osaka-jade").unwrap().1.line, rgb(0x32473b));

        let (_, scheme) = parse_base16("base00: 181818\nbase05: d8d8d8", "old").unwrap();
        assert_eq!(scheme.background, rgb(0x181818));
        assert_eq!(scheme.red, SLOGGER.palette().danger);
    }

    #[test]
    fn theme_names_are_unique_and_custom_files_join_the_list() {
        let dir = std::env::temp_dir().join(format!("slogger-themes-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in-a-folder")).unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        std::fs::write(dir.join("shack_red.toml"), JADE).unwrap();
        std::fs::write(dir.join("nord.toml"), JADE).unwrap();
        std::fs::write(dir.join("broken.toml"), "nope").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a theme").unwrap();
        std::fs::write(
            dir.join("tube.yaml"),
            "name: \"Tube\"\npalette:\n  base00: \"#231f20\"\n  base05: \"#d9d8d8\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("in-a-folder/colors.toml"), JADE).unwrap();

        let entries = themes_from(Some(&dir));
        std::fs::remove_dir_all(&dir).unwrap();

        let names = |source| -> Vec<String> {
            entries
                .iter()
                .filter(|e| e.source == source)
                .map(|e| e.theme.to_string())
                .collect()
        };
        let shipped = names(ThemeSource::Slogger);
        assert_eq!(shipped[0], "Light Soft");
        assert_eq!(shipped.last().map(String::as_str), Some("slogger"));
        assert_eq!(shipped.len(), 1 + LOOKS.len());
        assert_eq!(names(ThemeSource::Bundled).len(), theme_data::BUNDLED.len());
        // Iced already has a "Nord".
        assert_eq!(
            names(ThemeSource::Custom),
            ["In A Folder", "Nord (custom)", "Shack Red", "Tube"]
        );
        assert_eq!(names(ThemeSource::BuiltIn).len(), Theme::ALL.len());

        let unique: HashSet<String> = entries.iter().map(|e| e.theme.to_string()).collect();
        assert_eq!(unique.len(), entries.len());
        assert!(theme_by_name(&entries, "Osaka Jade").is_some());
        assert!(theme_by_name(&entries, "Nope").is_none());
    }

    #[test]
    fn the_default_theme_is_one_the_picker_offers() {
        let default = default_theme().to_string();
        assert_eq!(default, DEFAULT_THEME);
        assert!(theme_by_name(&themes_from(None), &default).is_some());
    }

    #[test]
    fn nothing_but_the_fixed_themes_without_a_themes_directory() {
        let entries = themes_from(None);
        assert_eq!(
            entries.len(),
            1 + LOOKS.len()
                + DUOS.len()
                + theme_data::BUNDLED.len()
                + theme_data::COMMUNITY.len()
                + Theme::ALL.len()
        );
    }

    /// Callsigns, frequencies, bands and modes are coloured so each can
    /// be told from the others: in every theme built from a palette, no
    /// two of them share a hue.
    #[test]
    fn data_kinds_are_told_apart_by_hue_in_every_palette_theme() {
        let palettes = schemes(theme_data::bundled())
            .chain(schemes(theme_data::community()))
            .chain(Theme::ALL.iter().cloned())
            .chain([app_theme()]);
        for theme in palettes {
            let h = hues(&theme);
            let kinds = [("call", h.call), ("freq", h.freq), ("band", h.band), ("mode", h.mode)];
            for (i, (what, color)) in kinds.iter().enumerate() {
                let [hue, sat, _] = to_hsl(*color);
                for (other, c) in &kinds[..i] {
                    let [other_hue, other_sat, _] = to_hsl(*c);
                    assert!(
                        sat < 0.15 || other_sat < 0.15 || theme_data::hue_gap(hue, other_hue) > 15.0,
                        "{theme}: {what} and {other} look alike"
                    );
                }
            }
            // The bottom bar's tint never costs its text: it reads as
            // well there as on a pane, or well enough.
            let text = theme.palette().text;
            let floor = |ink: Color, enough: f32| contrast(ink, h.pane).min(enough);
            assert!(contrast(text, h.strip) >= floor(text, 4.5), "{theme}: text on the bottom bar");
            assert!(
                contrast(h.muted, h.strip) >= floor(h.muted, 2.8),
                "{theme}: dim text on the bottom bar"
            );
        }
    }

    #[test]
    fn designed_themes_can_be_read_wherever_they_put_text() {
        for (theme, look) in designed().chain(duos()).zip(LOOKS.iter().chain(DUOS)) {
            let name = look.name;
            let h = hues(&theme);
            let field = rgb(look.field);
            let text = rgb(look.text);
            // Nothing is nudged: the theme shows the colours as chosen.
            assert_eq!((h.call, h.freq, h.muted), (rgb(look.call), rgb(look.freq), rgb(look.muted)));
            assert_eq!((h.band, h.mode), (text, text), "{name}");
            let p = theme.palette();
            assert_eq!((p.background, p.text), (field, text), "{name}");

            let reads = |what: &str, ink: Color, ground: Color, min: f32| {
                let ratio = contrast(ink, ground);
                assert!(ratio >= min, "{name}: {what} is only {ratio:.1}:1");
            };
            reads("text", text, field, 6.0);
            reads("bar text", h.bar_text, h.bar, 4.5);
            reads("button text", h.button_text, h.button, 4.5);
            reads("frame text", ink_toward(text, h.chrome), h.chrome, 4.5);
            reads("text on a pane", text, h.pane, 5.5);
            reads("muted text on a pane", h.muted, h.pane, 4.0);
            reads("bar on its pane", h.bar, h.pane, 1.3);
            for (what, ink) in [("text", text), ("call", h.call), ("freq", h.freq)] {
                let on_bar = h.select_text.unwrap_or(ink);
                reads(&format!("{what} on a selected row"), on_bar, h.select, 4.5);
                reads(&format!("{what} on a hovered row"), ink, rgb(look.surface), 4.0);
            }
            for (what, fill) in [("good", h.good), ("warn", h.warn), ("bad", h.bad)] {
                reads(&format!("{what} cell"), ink_on(fill), fill, 4.5);
                reads(&format!("{what} status text"), fill, field, 3.0);
            }
            // The frame and the bars are tones of their own.
            assert!(
                h.chrome != h.pane && h.pane != field && h.chrome != field,
                "{name}: frame, pane and data need a tone each"
            );
            assert!(contrast(h.pane, field) >= 1.1, "{name}: fields are lost in the pane");
        }
    }

    #[test]
    fn every_shipped_theme_has_readable_table_text() {
        for entry in themes_from(None) {
            let theme = &entry.theme;
            let background = theme.palette().background;
            let h = hues(theme);
            for c in [h.muted, h.call, h.freq, h.band, h.mode] {
                assert!(contrast(c, background) >= 4.4, "{theme}");
            }
        }
    }

    #[test]
    fn rig_freq_groups_mhz_khz_and_tens_of_hz() {
        assert_eq!(format_rig_freq(14_074_000), "14.074.00");
        assert_eq!(format_rig_freq(7_005_250), "7.005.25");
        assert_eq!(format_rig_freq(144_200_000), "144.200.00");
    }
}
