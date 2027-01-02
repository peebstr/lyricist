use gtk::{Align, Orientation, glib, pango, prelude::*};

pub const TEXT: &str = "#e6e6e6";
pub const QUIET: &str = "#8a8a8a";
pub const DIM: &str = "#4a4a4a";
pub const RAISED: &str = "#2a2a2a";
pub const NOW: &str = "#5fd7ff";
pub const UNSURE: &str = "#ffd75f";
pub const WRONG: &str = "#ff6e6e";
pub const CHECKED: &str = "#87d787";
pub const BACKING: &str = "#c9a0ff";
pub const FONT: &str = "JetBrains Mono, JetBrainsMono Nerd Font, Noto Sans Mono CJK JP, monospace";

macro_rules! on {
    ($page:expr, $p:ident, |$($a:pat_param),*| $body:expr) => {{
        let weak = std::rc::Rc::downgrade($page);
        move |$($a),*| if let Some($p) = weak.upgrade() { $body }
    }};
}
pub(crate) use on;

pub fn css() -> String {
    format!("
window, list, listview, scrolledwindow {{ background: #000; color: {TEXT}; }}
* {{ font-family: {FONT}; font-size: 13px; }}
.stage {{ font-size: 30px; }} .reading {{ font-size: 17px; }} .near {{ font-size: 15px; color: {QUIET}; }}
.clock {{ font-size: 22px; }} .title {{ font-weight: bold; font-size: 15px; }}
.quiet {{ color: {QUIET}; }} .dim {{ color: {DIM}; }} .wrong {{ color: {WRONG}; }} .unsure {{ color: {UNSURE}; }} .now {{ color: {NOW}; }} .checked {{ color: {CHECKED}; }}
button {{ background: none; border: none; box-shadow: none; border-radius: 0; padding: 4px 8px; min-height: 0; color: {TEXT}; }}
button:hover {{ background: #303030; }} button:disabled {{ color: {DIM}; }} button.on {{ background: {TEXT}; color: #000; }}
paned > separator {{ background: {RAISED}; }}
row {{ padding: 3px 12px; border-radius: 0; }} row:hover {{ background: #141414; }} row:selected {{ background: {RAISED}; color: {TEXT}; }}
row:focus-visible {{ outline: 1px solid {QUIET}; outline-offset: -1px; }}
entry {{ background: #1c1c1c; color: {TEXT}; border-radius: 0; padding: 8px; }} entry.words text {{ font-size: 22px; }} entry.search {{ padding: 2px 8px; min-height: 26px; }}
entry:focus-within {{ outline: 1px solid {QUIET}; outline-offset: -1px; }}
textview.paper, textview.paper text {{ background: #1c1c1c; color: {TEXT}; }} textview.paper {{ font-size: 15px; }}
dropdown > button {{ background: none; }} popover > contents {{ background: #1c1c1c; color: {TEXT}; border-radius: 0; }}
")
}

pub fn rgb(color: &str) -> (f64, f64, f64) {
    let part = |i: usize| u8::from_str_radix(&color[i..i + 2], 16).unwrap() as f64 / 255.;
    (part(1), part(3), part(5))
}

pub fn escape(text: &str) -> glib::GString {
    glib::markup_escape_text(text)
}

pub fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.).wrap(true).wrap_mode(pango::WrapMode::WordChar).css_classes(classes.to_vec()).build()
}

pub fn line(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
}

pub fn row(spacing: i32, children: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    let b = gtk::Box::new(Orientation::Horizontal, spacing);
    children.iter().for_each(|c| b.append(c.as_ref()));
    b
}

pub fn column(spacing: i32, children: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    let b = row(spacing, children);
    b.set_orientation(Orientation::Vertical);
    b
}

pub fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build()
}

pub fn margins(w: &impl IsA<gtk::Widget>, start: i32, end: i32, top: i32, bottom: i32) {
    w.set_margin_start(start);
    w.set_margin_end(end);
    w.set_margin_top(top);
    w.set_margin_bottom(bottom);
}

pub fn button(text: &str, key: &str) -> gtk::Button {
    let hint = if key.is_empty() { String::new() } else { format!("  <span alpha='55%'>{}</span>", escape(key)) };
    let label = gtk::Label::builder().use_markup(true).label(format!("{}{hint}", escape(text))).build();
    gtk::Button::builder().focusable(false).child(&label).valign(Align::Center).build()
}

pub fn lit(w: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on { w.add_css_class(class) } else { w.remove_css_class(class) }
}

pub fn clock(t: f64, places: usize) -> String {
    let unit = 10f64.powi(places as i32);
    let t = (t * unit).round() / unit;
    format!("{}:{:0width$.places$}", (t / 60.) as u64, t % 60., width = if places > 0 { places + 3 } else { 2 })
}
