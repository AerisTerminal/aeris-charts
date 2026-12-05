use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn required_string<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    let mut current = value;
    for key in path {
        current = current
            .get(key)
            .unwrap_or_else(|| panic!("missing style token `{}`", path.join(".")));
    }
    current
        .as_str()
        .unwrap_or_else(|| panic!("style token `{}` must be a string", path.join(".")))
}

fn required_u8(value: &Value, path: &[&str]) -> u8 {
    let mut current = value;
    for key in path {
        current = current
            .get(key)
            .unwrap_or_else(|| panic!("missing style token `{}`", path.join(".")));
    }
    let number = current
        .as_u64()
        .unwrap_or_else(|| panic!("style token `{}` must be an integer", path.join(".")));
    u8::try_from(number)
        .unwrap_or_else(|_| panic!("style token `{}` must fit in one byte", path.join(".")))
}

fn required_f64(value: &Value, path: &[&str]) -> f64 {
    let mut current = value;
    for key in path {
        current = current
            .get(key)
            .unwrap_or_else(|| panic!("missing style token `{}`", path.join(".")));
    }
    current
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
        .unwrap_or_else(|| {
            panic!(
                "style token `{}` must be a finite non-negative number",
                path.join(".")
            )
        })
}

fn rgb(css: &str, name: &str) -> (u8, u8, u8) {
    let hex = css
        .strip_prefix('#')
        .unwrap_or_else(|| panic!("style token `{name}` must use #rrggbb syntax"));
    assert_eq!(hex.len(), 6, "style token `{name}` must use #rrggbb syntax");
    let byte = |start| {
        u8::from_str_radix(&hex[start..start + 2], 16)
            .unwrap_or_else(|_| panic!("style token `{name}` must use #rrggbb syntax"))
    };
    (byte(0), byte(2), byte(4))
}

fn emit_color(output: &mut String, name: &str, css: &str) {
    let (red, green, blue) = rgb(css, name);
    output.push_str(&format!("pub const {name}_CSS: &str = \"{css}\";\n"));
    output.push_str(&format!(
        "pub const {name}_RGB: (u8, u8, u8) = (0x{red:02x}, 0x{green:02x}, 0x{blue:02x});\n"
    ));
}

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let tokens_path = manifest_dir.join("style_tokens.json");
    println!("cargo:rerun-if-changed={}", tokens_path.display());

    let source = fs::read_to_string(&tokens_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", tokens_path.display()));
    let tokens: Value = serde_json::from_str(&source)
        .unwrap_or_else(|error| panic!("invalid {}: {error}", tokens_path.display()));
    let default_theme = required_string(&tokens, &["default_theme"]);
    assert!(
        matches!(default_theme, "light" | "dark"),
        "default_theme must be light or dark"
    );

    let mut output = String::from("// Generated from aeris_charts_core/style_tokens.json.\n");
    output.push_str(&format!(
        "pub const DEFAULT_THEME_NAME: &str = \"{default_theme}\";\n"
    ));
    let border_width = required_f64(&tokens, &["border_width"]);
    output.push_str(&format!(
        "pub const BORDER_WIDTH: f64 = {border_width:?};\n"
    ));
    for (field, suffix) in [
        ("xs", "XS"),
        ("sm", "SM"),
        ("md", "MD"),
        ("lg", "LG"),
        ("xl", "XL"),
        ("2xl", "2XL"),
        ("full", "FULL"),
    ] {
        let radius = required_f64(&tokens, &["radius", field]);
        output.push_str(&format!("pub const RADIUS_{suffix}: f64 = {radius:?};\n"));
    }
    for (field, name) in [("sans", "FONT_SANS"), ("mono", "FONT_MONO")] {
        let family = required_string(&tokens, &["font", field]);
        output.push_str(&format!("pub const {name}: &str = {family:?};\n"));
    }

    // Theme colors: every `light` token has a `dark` counterpart, emitted as
    // `{LIGHT|DARK|DEFAULT}_{TOKEN}_{CSS|RGB}` with the token name kept from the design system.
    let theme_keys = |theme: &str| -> Vec<String> {
        tokens
            .get(theme)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("missing style token group `{theme}`"))
            .keys()
            .cloned()
            .collect()
    };
    let keys = theme_keys("light");
    assert_eq!(
        keys,
        theme_keys("dark"),
        "light and dark themes must define the same tokens"
    );
    let default_prefix = default_theme.to_ascii_uppercase();
    for key in &keys {
        let suffix = key.to_ascii_uppercase();
        for theme in ["light", "dark"] {
            let prefix = theme.to_ascii_uppercase();
            emit_color(
                &mut output,
                &format!("{prefix}_{suffix}"),
                required_string(&tokens, &[theme, key]),
            );
        }
        output.push_str(&format!(
            "pub const DEFAULT_{suffix}_CSS: &str = {default_prefix}_{suffix}_CSS;\n"
        ));
        output.push_str(&format!(
            "pub const DEFAULT_{suffix}_RGB: (u8, u8, u8) = {default_prefix}_{suffix}_RGB;\n"
        ));
    }

    // Theme-independent alphas: `accent_hover` is `--accent` at 80% (`color-mix` with
    // `transparent`), order-book bars fill at 0.8, volume columns and area gradients use theirs.
    for (field, name) in [
        ("accent_hover", "ACCENT_HOVER_ALPHA"),
        ("order_book_fill", "ORDER_BOOK_FILL_ALPHA"),
        ("volume", "MARKET_VOLUME_ALPHA"),
        ("area_fill_strong", "AREA_FILL_STRONG_ALPHA"),
        ("area_fill_faint", "AREA_FILL_FAINT_ALPHA"),
    ] {
        let alpha = required_u8(&tokens, &["alpha", field]);
        output.push_str(&format!("pub const {name}: u8 = 0x{alpha:02x};\n"));
    }
    let edge_fade = required_f64(&tokens, &["order_book", "edge_fade"]);
    assert!(edge_fade <= 1.0, "order_book.edge_fade must be a fraction");
    output.push_str(&format!(
        "pub const ORDER_BOOK_EDGE_FADE: f64 = {edge_fade:?};\n"
    ));

    // Chart roles that the design system names by use rather than by token. Each is an alias so
    // every backend and host stays attached to the design-system tokens:
    // - axis text is app content text (`text-default`);
    // - crosshair lines are a stronger rule (`border-divider-strong`);
    // - crosshair labels are the inverse fill in light and the pressed fill in dark;
    // - a pane separator's hover state is its border's hover token.
    for (prefix, label) in [
        ("LIGHT", "LIGHT_BUTTON_INVERSE_BG"),
        ("DARK", "DARK_ACTIVE_BG"),
    ] {
        for (role, token) in [
            ("AXIS_TEXT", format!("{prefix}_TEXT_DEFAULT")),
            ("CROSSHAIR", format!("{prefix}_BORDER_DIVIDER_STRONG")),
            ("CROSSHAIR_LABEL", label.to_owned()),
            ("SEPARATOR_HOVER", format!("{prefix}_BORDER_PRIMARY_HOVER")),
        ] {
            output.push_str(&format!(
                "pub const {prefix}_{role}_CSS: &str = {token}_CSS;\n"
            ));
            output.push_str(&format!(
                "pub const {prefix}_{role}_RGB: (u8, u8, u8) = {token}_RGB;\n"
            ));
        }
    }
    for role in [
        "AXIS_TEXT",
        "CROSSHAIR",
        "CROSSHAIR_LABEL",
        "SEPARATOR_HOVER",
    ] {
        output.push_str(&format!(
            "pub const DEFAULT_{role}_CSS: &str = {default_prefix}_{role}_CSS;\n"
        ));
        output.push_str(&format!(
            "pub const DEFAULT_{role}_RGB: (u8, u8, u8) = {default_prefix}_{role}_RGB;\n"
        ));
    }

    let output_path = Path::new(&env::var_os("OUT_DIR").expect("out dir")).join("style_tokens.rs");
    fs::write(&output_path, output)
        .unwrap_or_else(|error| panic!("failed to write {}: {error}", output_path.display()));
}
