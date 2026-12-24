//! What the web app ships and the native one embeds: the page, its styles and its version.

pub const HTML: &str = include_str!("../../../../index.html");
/// In document order.
pub const CSS: &[&str] = &[
    include_str!("../../../../offline-v5.css"),
    include_str!("../../../../vendor/fonts/ui.css"),
    include_str!("../../../../shared/inhouse-services-updater/updater.css"),
];

/// `APP_VERSION` of the inert block of `index.html`.
pub fn version() -> &'static str {
    let at = HTML.find("APP_VERSION").map_or("", |i| &HTML[i..]);
    at.split(['\'', '"']).nth(1).unwrap_or("0.0.0")
}

#[cfg(test)]
#[test]
fn the_version_is_the_one_of_the_page() {
    let v: Vec<u32> = version().split('.').map(|p| p.parse().unwrap()).collect();
    assert_eq!(v.len(), 3);
}
