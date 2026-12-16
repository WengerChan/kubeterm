//! Terminal colour schemes. The eleven built-ins are motty's list (same colours,
//! same names); extra schemes can be dropped into `~/.kubeterm/schemes/*.xresources`
//! in the Xresources format motty also reads. The application theme is derived
//! from the selected scheme (see `theme.rs`), so one choice re-skins the window.

use std::fs;
use std::path::PathBuf;

use crate::config;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scheme {
    pub id: String,
    pub name: String,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Scheme {
    pub fn is_dark(&self) -> bool {
        luminance(self.background) < 0.5
    }
}

/// The paper shell is light, so a fresh install starts with the matching light
/// terminal scheme. Other schemes remain selectable for the terminal canvas.
pub const DEFAULT_ID: &str = "github-light";

/// motty's built-in schemes, in the order motty's settings list them.
struct Builtin {
    id: &'static str,
    name: &'static str,
    background: [u8; 3],
    foreground: [u8; 3],
    cursor: [u8; 3],
    ansi: [[u8; 3]; 16],
}

const BUILTIN: [Builtin; 11] = [
    Builtin {
        id: "windows-terminal",
        name: "Windows Terminal",
        background: [12, 12, 12],
        foreground: [204, 204, 204],
        cursor: [255, 255, 255],
        ansi: [
            [12, 12, 12],
            [197, 15, 31],
            [19, 161, 14],
            [193, 156, 0],
            [0, 55, 218],
            [136, 23, 152],
            [58, 150, 221],
            [204, 204, 204],
            [118, 118, 118],
            [231, 72, 86],
            [22, 198, 12],
            [249, 241, 165],
            [59, 120, 255],
            [180, 0, 158],
            [97, 214, 214],
            [242, 242, 242],
        ],
    },
    Builtin {
        id: "dracula",
        name: "Dracula",
        background: [40, 42, 54],
        foreground: [248, 248, 242],
        cursor: [248, 248, 242],
        ansi: [
            [59, 61, 77],
            [255, 85, 85],
            [80, 250, 123],
            [241, 250, 140],
            [189, 147, 249],
            [255, 121, 198],
            [139, 233, 253],
            [248, 248, 242],
            [98, 114, 164],
            [255, 110, 110],
            [105, 255, 148],
            [255, 255, 165],
            [214, 172, 255],
            [255, 146, 223],
            [164, 255, 255],
            [255, 255, 255],
        ],
    },
    Builtin {
        id: "nord",
        name: "Nord",
        background: [46, 52, 64],
        foreground: [216, 222, 233],
        cursor: [216, 222, 233],
        ansi: [
            [59, 66, 82],
            [191, 97, 106],
            [163, 190, 140],
            [235, 203, 139],
            [129, 161, 193],
            [180, 142, 173],
            [136, 192, 208],
            [229, 233, 240],
            [76, 86, 106],
            [208, 122, 130],
            [177, 204, 154],
            [240, 216, 160],
            [146, 176, 206],
            [194, 157, 189],
            [143, 188, 187],
            [236, 239, 244],
        ],
    },
    Builtin {
        id: "one-dark",
        name: "One Dark",
        background: [40, 44, 52],
        foreground: [171, 178, 191],
        cursor: [82, 139, 255],
        ansi: [
            [63, 68, 81],
            [224, 108, 117],
            [152, 195, 121],
            [229, 192, 123],
            [97, 175, 239],
            [198, 120, 221],
            [86, 182, 194],
            [171, 178, 191],
            [92, 99, 112],
            [240, 126, 135],
            [169, 212, 138],
            [240, 207, 141],
            [116, 189, 245],
            [214, 138, 234],
            [104, 197, 208],
            [255, 255, 255],
        ],
    },
    Builtin {
        id: "tokyo-night",
        name: "Tokyo Night",
        background: [26, 27, 38],
        foreground: [192, 202, 245],
        cursor: [192, 202, 245],
        ansi: [
            [50, 52, 74],
            [247, 118, 142],
            [158, 206, 106],
            [224, 175, 104],
            [122, 162, 247],
            [187, 154, 247],
            [125, 207, 255],
            [169, 177, 214],
            [65, 72, 104],
            [255, 137, 157],
            [176, 224, 124],
            [240, 189, 122],
            [141, 179, 255],
            [202, 171, 255],
            [143, 219, 255],
            [192, 202, 245],
        ],
    },
    Builtin {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        background: [40, 40, 40],
        foreground: [235, 219, 178],
        cursor: [235, 219, 178],
        ansi: [
            [60, 56, 54],
            [204, 36, 29],
            [152, 151, 26],
            [215, 153, 33],
            [69, 133, 136],
            [177, 98, 134],
            [104, 157, 106],
            [168, 153, 132],
            [146, 131, 116],
            [251, 73, 52],
            [184, 187, 38],
            [250, 189, 47],
            [131, 165, 152],
            [211, 134, 155],
            [142, 192, 124],
            [235, 219, 178],
        ],
    },
    Builtin {
        id: "monokai",
        name: "Monokai",
        background: [39, 40, 34],
        foreground: [248, 248, 242],
        cursor: [248, 248, 240],
        ansi: [
            [62, 61, 50],
            [249, 38, 114],
            [166, 226, 46],
            [244, 191, 117],
            [102, 217, 239],
            [174, 129, 255],
            [161, 239, 228],
            [248, 248, 242],
            [117, 113, 94],
            [255, 77, 141],
            [184, 238, 79],
            [255, 208, 140],
            [128, 227, 245],
            [192, 157, 255],
            [184, 246, 238],
            [255, 255, 255],
        ],
    },
    Builtin {
        id: "solarized-dark",
        name: "Solarized Dark",
        background: [0, 43, 54],
        foreground: [131, 148, 150],
        cursor: [147, 161, 161],
        ansi: [
            [7, 54, 66],
            [220, 50, 47],
            [133, 153, 0],
            [181, 137, 0],
            [38, 139, 210],
            [211, 54, 130],
            [42, 161, 152],
            [238, 232, 213],
            [88, 110, 117],
            [236, 95, 92],
            [163, 182, 0],
            [217, 164, 0],
            [74, 163, 232],
            [224, 80, 154],
            [60, 192, 181],
            [253, 246, 227],
        ],
    },
    Builtin {
        id: "solarized-light",
        name: "Solarized Light",
        background: [253, 246, 227],
        foreground: [101, 123, 131],
        cursor: [88, 110, 117],
        ansi: [
            [7, 54, 66],
            [220, 50, 47],
            [133, 153, 0],
            [181, 137, 0],
            [38, 139, 210],
            [211, 54, 130],
            [42, 161, 152],
            [238, 232, 213],
            [88, 110, 117],
            [203, 75, 22],
            [107, 129, 0],
            [154, 115, 0],
            [31, 119, 184],
            [176, 42, 110],
            [31, 138, 130],
            [147, 161, 161],
        ],
    },
    Builtin {
        id: "github-light",
        name: "GitHub Light",
        background: [255, 255, 255],
        foreground: [36, 41, 47],
        cursor: [9, 105, 218],
        ansi: [
            [36, 41, 47],
            [207, 34, 46],
            [17, 99, 41],
            [77, 45, 0],
            [9, 105, 218],
            [130, 80, 223],
            [27, 124, 131],
            [110, 119, 129],
            [87, 96, 106],
            [164, 14, 38],
            [26, 127, 55],
            [99, 60, 1],
            [33, 139, 255],
            [164, 117, 249],
            [49, 146, 170],
            [140, 149, 159],
        ],
    },
    Builtin {
        id: "one-light",
        name: "One Light",
        background: [250, 250, 250],
        foreground: [56, 58, 66],
        cursor: [82, 111, 255],
        ansi: [
            [56, 58, 66],
            [228, 86, 73],
            [80, 161, 79],
            [193, 132, 1],
            [64, 120, 242],
            [166, 38, 164],
            [1, 132, 188],
            [160, 161, 167],
            [105, 108, 119],
            [228, 86, 73],
            [80, 161, 79],
            [152, 104, 1],
            [64, 120, 242],
            [166, 38, 164],
            [1, 132, 188],
            [86, 88, 97],
        ],
    },
];

pub fn builtin() -> Vec<Scheme> {
    BUILTIN
        .iter()
        .map(|builtin| Scheme {
            id: builtin.id.to_string(),
            name: builtin.name.to_string(),
            background: builtin.background,
            foreground: builtin.foreground,
            cursor: builtin.cursor,
            ansi: builtin.ansi,
        })
        .collect()
}

/// Built-ins plus every `.xresources` file in the user's schemes directory.
pub fn all() -> Vec<Scheme> {
    let mut all = builtin();
    all.extend(dir_schemes());
    all
}

pub fn by_id(id: &str) -> Option<Scheme> {
    let wanted = id.trim().to_ascii_lowercase();
    if let Some(found) = BUILTIN.iter().find(|scheme| scheme.id == wanted) {
        return Some(Scheme {
            id: found.id.to_string(),
            name: found.name.to_string(),
            background: found.background,
            foreground: found.foreground,
            cursor: found.cursor,
            ansi: found.ansi,
        });
    }
    dir_schemes().into_iter().find(|scheme| scheme.id == wanted)
}

/// The scheme the user picked in config.toml (`theme = "dracula"`), falling back
/// to a known good dark scheme when the id is missing or unknown.
pub fn active() -> Scheme {
    config::load_config()
        .theme
        .as_deref()
        .and_then(by_id)
        .or_else(|| by_id(DEFAULT_ID))
        .unwrap_or_else(|| builtin().remove(0))
}

fn schemes_dir() -> PathBuf {
    config::data_dir().join("schemes")
}

/// `.xresources` files from the user's schemes directory, as schemes.
pub fn dir_schemes() -> Vec<Scheme> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(schemes_dir()) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("xresources"))
            != Some(true)
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("scheme");
        if let Some(scheme) = parse_xresources(stem, &text) {
            found.push(scheme);
        }
    }
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    found
}

/// Parses the subset of Xresources that describes a terminal palette: `background`,
/// `foreground`, `cursorColor`, `color0`..`color15`. Keys may be prefixed freely
/// (`*.background`, `URxvt.color1`, ...); only the final component matters.
pub fn parse_xresources(name: &str, text: &str) -> Option<Scheme> {
    let mut background = None;
    let mut foreground = None;
    let mut cursor = None;
    let mut colors: [Option<[u8; 3]>; 16] = [None; 16];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('!') || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key
            .trim()
            .trim_start_matches('*')
            .rsplit('.')
            .next()
            .unwrap_or(key)
            .trim_start_matches('*')
            .to_ascii_lowercase();
        let Some(color) = parse_hex(value.trim()) else {
            continue;
        };
        match key.as_str() {
            "background" => background = Some(color),
            "foreground" => foreground = Some(color),
            "cursorcolor" => cursor = Some(color),
            _ => {
                let digits = key.strip_prefix("color").unwrap_or("");
                if let Ok(index) = digits.parse::<usize>() {
                    if index < 16 {
                        colors[index] = Some(color);
                    }
                }
            }
        }
    }
    let background = background?;
    let foreground = foreground?;
    let builtin_default = builtin();
    let fallback = &builtin_default[0];
    let mut ansi = fallback.ansi;
    for (slot, value) in ansi.iter_mut().zip(colors.iter()) {
        if let Some(color) = value {
            *slot = *color;
        }
    }
    let id = name.trim().to_ascii_lowercase().replace(' ', "-");
    Some(Scheme {
        id,
        name: name.trim().to_string(),
        background,
        foreground,
        cursor: cursor.unwrap_or(foreground),
        ansi,
    })
}

fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#')?;
    match hex.len() {
        6 => Some([
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
        ]),
        _ => None,
    }
}

pub fn luminance(color: [u8; 3]) -> f32 {
    (0.2126 * color[0] as f32 + 0.7152 * color[1] as f32 + 0.0722 * color[2] as f32) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_list_matches_mottys_ids() {
        let builtins = builtin();
        let ids: Vec<&str> = builtins.iter().map(|scheme| scheme.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "windows-terminal",
                "dracula",
                "nord",
                "one-dark",
                "tokyo-night",
                "gruvbox-dark",
                "monokai",
                "solarized-dark",
                "solarized-light",
                "github-light",
                "one-light",
            ]
        );
        assert!(builtins.iter().all(|scheme| scheme.ansi.len() == 16));
    }

    #[test]
    fn the_default_scheme_pairs_with_the_light_paper_shell() {
        assert!(!by_id(DEFAULT_ID).unwrap().is_dark());
        assert!(by_id("tokyo-night").unwrap().is_dark());
        assert!(!by_id("github-light").unwrap().is_dark());
    }

    #[test]
    fn xresources_are_parsed_from_any_key_prefix() {
        let text = "\n! comment\n*.background: #101010\n*.foreground: #e0e0e0\n*.cursorColor: #ffcc00\n*.color1: #cc0000\nURxvt.color2: #00cc00\n*.color15: #ffffff\n";
        let scheme = parse_xresources("My Theme", text).unwrap();
        assert_eq!(scheme.id, "my-theme");
        assert_eq!(scheme.name, "My Theme");
        assert_eq!(scheme.background, [16, 16, 16]);
        assert_eq!(scheme.foreground, [224, 224, 224]);
        assert_eq!(scheme.cursor, [255, 204, 0]);
        assert_eq!(scheme.ansi[1], [204, 0, 0]);
        assert_eq!(scheme.ansi[2], [0, 204, 0]);
        assert_eq!(scheme.ansi[15], [255, 255, 255]);
        // ansi slots the file did not define fall back to the built-in defaults
        assert_eq!(scheme.ansi[3], builtin()[0].ansi[3]);
    }

    #[test]
    fn xresources_without_background_and_foreground_are_rejected() {
        assert!(parse_xresources("bad", "*.color1: #cc0000\n").is_none());
    }
}
