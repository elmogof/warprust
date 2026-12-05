//! Iconos de archivos al estilo de Material Icon Theme (VS Code), tomados de
//! los glifos de Material Design que traen las Nerd Fonts. Si no hay una
//! Nerd Font instalada, el explorador dibuja formas simples en su lugar.

/// Icono y color para una entrada del explorador.
pub fn for_entry(name: &str, is_dir: bool, open: bool) -> (char, u32) {
    let lower = name.to_ascii_lowercase();
    if is_dir {
        let color = match lower.as_str() {
            "src" | "lib" | "app" => 0x4caf50,
            "target" | "build" | "dist" | "out" | "bin" | "release" | "debug" => 0xef6c00,
            ".git" | ".github" => 0xe64a19,
            "node_modules" => 0x8bc34a,
            "docs" | "doc" => 0x42a5f5,
            "test" | "tests" | "__tests__" | "spec" => 0x00bfa5,
            "assets" | "resources" | "public" | "static" | "images" | "img" => 0x26a69a,
            "config" | ".vscode" | ".cargo" | ".config" => 0x7e57c2,
            "examples" => 0x26a69a,
            _ => 0x90a4ae,
        };
        let icon = if open { '\u{F0770}' } else { '\u{F024B}' };
        return (icon, color);
    }
    match lower.as_str() {
        "readme.md" | "readme" | "readme.txt" => return ('\u{F02FC}', 0x42a5f5),
        "cargo.lock" => return ('\u{F033E}', 0xffd54f),
        "cargo.toml" => return ('\u{E7A8}', 0xff7043),
        "package.json" => return ('\u{F0399}', 0x8bc34a),
        "dockerfile" | "docker-compose.yml" | "compose.yaml" => return ('\u{F0868}', 0x0288d1),
        ".gitignore" | ".gitattributes" | ".gitmodules" => return ('\u{E702}', 0xe64a19),
        "license" | "license.md" | "license.txt" => return ('\u{F0124}', 0xffca28),
        "makefile" => return ('\u{F0493}', 0xef5350),
        ".env" => return ('\u{F0493}', 0xfbc02d),
        _ => {}
    }
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "rs" => ('\u{E7A8}', 0xff7043),
        "md" | "markdown" => ('\u{F0354}', 0x42a5f5),
        "toml" => ('\u{E6B2}', 0x9e9e9e),
        "lock" => ('\u{F033E}', 0xffd54f),
        "json" | "jsonc" => ('\u{F0626}', 0xfbc02d),
        "yml" | "yaml" => ('\u{E6A8}', 0xff5252),
        "js" | "mjs" | "cjs" => ('\u{F031E}', 0xffca28),
        "ts" | "mts" => ('\u{F06E6}', 0x0288d1),
        "jsx" | "tsx" => ('\u{F0708}', 0x00bcd4),
        "py" => ('\u{F0320}', 0x3d7ab8),
        "go" => ('\u{F07D3}', 0x00acc1),
        "java" => ('\u{F0B37}', 0xf44336),
        "c" | "h" => ('\u{F0671}', 0x0288d1),
        "cpp" | "cc" | "hpp" => ('\u{F0672}', 0x0288d1),
        "cs" => ('\u{F031B}', 0x7cb342),
        "html" | "htm" => ('\u{F031D}', 0xe44d26),
        "css" | "scss" | "sass" | "less" => ('\u{F031C}', 0x42a5f5),
        "vue" => ('\u{F0844}', 0x41b883),
        "svelte" => ('\u{E697}', 0xff5722),
        "sh" | "bash" | "zsh" | "fish" => ('\u{F018D}', 0x4caf50),
        "ps1" | "psm1" | "psd1" => ('\u{F0A0A}', 0x29b6f6),
        "bat" | "cmd" => ('\u{F018D}', 0xc0ca33),
        "exe" | "msi" | "dll" => ('\u{F08C6}', 0xe57373),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => ('\u{F021F}', 0x26a69a),
        "zip" | "tar" | "gz" | "7z" | "rar" | "xz" => ('\u{F05C4}', 0xafb42b),
        "pdf" => ('\u{F0226}', 0xf44336),
        "sql" | "db" | "sqlite" | "pdb" => ('\u{F01BC}', 0xffca28),
        "txt" | "log" => ('\u{F0219}', 0x90a4ae),
        "xml" => ('\u{F05C0}', 0xff9800),
        "d" => ('\u{F0214}', 0xff7043),
        _ if lower.starts_with('.') => ('\u{F0493}', 0x90a4ae),
        _ => ('\u{F0214}', 0x90a4ae),
    }
}
