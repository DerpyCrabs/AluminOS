//! Manifest associations from derp desktop revision68ce81b; fixture regression
//! keeps launch classification aligned. Unknown targets need server resolution.
use crate::{Kind,Error};
const ASSOCIATIONS:&[(Kind,&[&str])]=&[
    (Kind::Image, &[".jpg",".jpeg",".png",".gif",".webp",".bmp",".svg",".ico"]),
    (Kind::Video, &[".mp4",".webm",".ogv",".mov",".avi",".mkv",".m4v"]),
    (Kind::Audio, &[".mp3",".wav",".ogg",".oga",".m4a",".flac",".aac",".opus"]),
    (Kind::Text, &[".txt",".md",".json",".xml",".csv",".tsv",".log",".yaml",".yml",".ini",".conf",".sh",".bat",".ps1",".js",".ts",".jsx",".tsx",".css",".scss",".html",".py",".java",".c",".cpp",".h",".cs",".go",".rs",".php",".rb",".swift",".kt",".sql",".toml",".jsonc",".jsonl",".ndjson",".desktop",".service",".socket",".timer",".target",".cfg",".config",".env",".fish",".zsh",".bash",".nix",".lua",".srt",".vtt",".ass",".diff",".patch",".properties"]),
    (Kind::Reader, &[".pdf",".epub",".fb2",".fb2.zip",".docx",".odt"]),
];
pub fn classify(path:&str,reader:bool)->Result<Kind,Error> {
    if path.is_empty() {return Ok(Kind::Directory);}
    for (kind,suffixes) in ASSOCIATIONS {
        if suffixes.iter().any(|suffix|path.get(path.len().saturating_sub(suffix.len())..).is_some_and(|ending|ending.eq_ignore_ascii_case(suffix))) {return Ok(*kind);}
    }
    if reader {Ok(Kind::Directory)}else{Err(Error::Path)}
}
