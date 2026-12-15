//! Lightweight VS Code-style syntax highlighter and native Markdown renderer
//! for the GitManager Mini File Viewer.

use gpui_kit::component::{h_flex, v_flex, StyledExt as _};
use gpui_kit::{FontStyle, FontWeight, HighlightStyle, Hsla, StyledText, *};
use std::ops::Range;

/// Returns `true` when `path` is a Markdown document (`.md`, `.mdx`, `.markdown`).
pub fn is_markdown_path(path: &str) -> bool {
	let lower = path.to_ascii_lowercase();
	lower.ends_with(".md") || lower.ends_with(".mdx") || lower.ends_with(".markdown")
}

#[derive(Clone, Copy)]
struct Palette {
	keyword: Hsla,
	control: Hsla,
	string: Hsla,
	number: Hsla,
	comment: Hsla,
	type_name: Hsla,
	function: Hsla,
	key: Hsla,
	accent: Hsla,
	inline_code_bg: Hsla,
}

fn palette(dark: bool) -> Palette {
	if dark {
		// VS Code Dark+ inspired palette
		Palette {
			keyword: rgb(0x569cd6).into(),
			control: rgb(0xc586c0).into(),
			string: rgb(0xce9178).into(),
			number: rgb(0xb5cea8).into(),
			comment: rgb(0x6a9955).into(),
			type_name: rgb(0x4ec9b0).into(),
			function: rgb(0xdcdcaa).into(),
			key: rgb(0x9cdcfe).into(),
			accent: rgb(0xf06d2f).into(),
			inline_code_bg: rgba(0xffffff18).into(),
		}
	} else {
		// VS Code Light+ inspired palette
		Palette {
			keyword: rgb(0x0000ff).into(),
			control: rgb(0xaf00db).into(),
			string: rgb(0xa31515).into(),
			number: rgb(0x098658).into(),
			comment: rgb(0x008000).into(),
			type_name: rgb(0x267f99).into(),
			function: rgb(0x795e26).into(),
			key: rgb(0x0451a5).into(),
			accent: rgb(0xd9571d).into(),
			inline_code_bg: rgba(0x00000012).into(),
		}
	}
}

fn style_color(color: Hsla) -> HighlightStyle {
	HighlightStyle {
		color: Some(color),
		..Default::default()
	}
}

fn is_control_keyword(word: &str) -> bool {
	matches!(
		word,
		"if" | "else"
			| "match"
			| "for"
			| "while"
			| "loop"
			| "break"
			| "continue"
			| "return"
			| "yield"
			| "await"
			| "try"
			| "catch"
			| "finally"
			| "throw"
			| "switch"
			| "case"
			| "default"
			| "import"
			| "export"
			| "from"
			| "as"
			| "with"
			| "elif"
			| "pass"
			| "raise"
	)
}

fn is_lang_keyword(word: &str) -> bool {
	matches!(
		word,
		"fn" | "pub"
			| "let"
			| "mut"
			| "const"
			| "static"
			| "struct"
			| "enum"
			| "impl"
			| "trait"
			| "type"
			| "where"
			| "mod"
			| "use"
			| "crate"
			| "self"
			| "Self"
			| "super"
			| "async"
			| "unsafe"
			| "extern"
			| "move"
			| "ref"
			| "in"
			| "true"
			| "false"
			| "null"
			| "None"
			| "Some"
			| "Ok"
			| "Err"
			| "def"
			| "class"
			| "lambda"
			| "and"
			| "or"
			| "not"
			| "is"
			| "function"
			| "var"
			| "interface"
			| "extends"
			| "implements"
			| "new"
			| "this"
			| "void"
			| "int"
			| "float"
			| "bool"
			| "str"
			| "usize"
			| "isize"
			| "u8"
			| "u16"
			| "u32"
			| "u64"
			| "i8"
			| "i16"
			| "i32"
			| "i64"
			| "f32"
			| "f64"
	)
}

/// Highlights a single line of source code using VS Code Dark+/Light+ colors.
pub fn highlight_code_line(line: &str, path: &str, dark: bool) -> StyledText {
	if line.is_empty() {
		return StyledText::new(" ");
	}
	let pal = palette(dark);
	let lower_path = path.to_ascii_lowercase();
	let is_hash_comment_lang = lower_path.ends_with(".py")
		|| lower_path.ends_with(".toml")
		|| lower_path.ends_with(".yml")
		|| lower_path.ends_with(".yaml")
		|| lower_path.ends_with(".sh")
		|| lower_path.ends_with(".ps1")
		|| lower_path.ends_with(".gitignore")
		|| lower_path.ends_with(".env");
	let is_md = is_markdown_path(&lower_path);
	let is_kv_lang = lower_path.ends_with(".json")
		|| lower_path.ends_with(".toml")
		|| lower_path.ends_with(".yml")
		|| lower_path.ends_with(".yaml");

	let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
	let bytes = line.as_bytes();
	let len = bytes.len();

	// Markdown source highlighting
	if is_md {
		let trimmed = line.trim_start();
		if trimmed.starts_with('#') {
			runs.push((
				0..len,
				HighlightStyle {
					color: Some(pal.keyword),
					font_weight: Some(FontWeight::BOLD),
					..Default::default()
				},
			));
			return StyledText::new(line.to_string()).with_highlights(runs);
		}
		if trimmed.starts_with("```") {
			runs.push((0..len, style_color(pal.comment)));
			return StyledText::new(line.to_string()).with_highlights(runs);
		}
		if trimmed.starts_with('>') {
			runs.push((
				0..len,
				HighlightStyle {
					color: Some(pal.comment),
					font_style: Some(FontStyle::Italic),
					..Default::default()
				},
			));
			return StyledText::new(line.to_string()).with_highlights(runs);
		}
		// Highlight inline backticks and **bold** in markdown source
		let mut i = 0usize;
		while i < len {
			if bytes[i] == b'`' {
				let start = i;
				i += 1;
				while i < len && bytes[i] != b'`' {
					i += 1;
				}
				if i < len {
					i += 1;
				}
				runs.push((
					start..i,
					HighlightStyle {
						color: Some(pal.string),
						background_color: Some(pal.inline_code_bg),
						..Default::default()
					},
				));
				continue;
			}
			if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'*' {
				let start = i;
				i += 2;
				while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'*') {
					i += 1;
				}
				if i + 1 < len {
					i += 2;
					runs.push((
						start..i,
						HighlightStyle {
							color: Some(pal.key),
							font_weight: Some(FontWeight::BOLD),
							..Default::default()
						},
					));
					continue;
				}
			}
			i += 1;
		}
		return StyledText::new(line.to_string()).with_highlights(runs);
	}

	let mut i = 0usize;
	while i < len {
		let b = bytes[i];

		// Line comments: // or # (for Python/TOML/YAML/Shell)
		if (b == b'/' && i + 1 < len && bytes[i + 1] == b'/')
			|| (is_hash_comment_lang && b == b'#')
			|| (b == b'-' && i + 1 < len && bytes[i + 1] == b'-' && lower_path.ends_with(".sql"))
		{
			runs.push((
				i..len,
				HighlightStyle {
					color: Some(pal.comment),
					font_style: Some(FontStyle::Italic),
					..Default::default()
				},
			));
			break;
		}

		// Rust/Python attributes & decorators: #[...] or @decorator
		if (b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
			|| (b == b'@' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic())
		{
			let start = i;
			i += 1;
			while i < len && bytes[i] != b' ' && bytes[i] != b'(' {
				i += 1;
			}
			runs.push((start..i, style_color(pal.function)));
			continue;
		}

		// Quoted strings ("...", '...', `...`)
		if b == b'"' || b == b'\'' || b == b'`' {
			let quote = b;
			let start = i;
			i += 1;
			while i < len {
				if bytes[i] == b'\\' && i + 1 < len {
					i += 2;
					continue;
				}
				if bytes[i] == quote {
					i += 1;
					break;
				}
				i += 1;
			}
			// In JSON, quoted keys before ':' get key color
			let mut next = i;
			while next < len && bytes[next].is_ascii_whitespace() {
				next += 1;
			}
			let color = if is_kv_lang && quote == b'"' && next < len && bytes[next] == b':' {
				pal.key
			} else {
				pal.string
			};
			runs.push((start..i, style_color(color)));
			continue;
		}

		// Numbers
		if b.is_ascii_digit() {
			let start = i;
			i += 1;
			while i < len
				&& (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
			{
				i += 1;
			}
			runs.push((start..i, style_color(pal.number)));
			continue;
		}

		// Identifiers, keywords, types, functions, macros
		if b.is_ascii_alphabetic() || b == b'_' {
			let start = i;
			i += 1;
			while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-') {
				if bytes[i] == b'-' && !is_kv_lang {
					break;
				}
				i += 1;
			}
			let word = &line[start..i];
			let next_char = bytes.get(i).copied();

			if is_control_keyword(word) {
				runs.push((start..i, style_color(pal.control)));
			} else if is_lang_keyword(word) {
				runs.push((start..i, style_color(pal.keyword)));
			} else if next_char == Some(b'!') {
				runs.push((start..i + 1, style_color(pal.function)));
				i += 1;
			} else if next_char == Some(b'(') {
				runs.push((start..i, style_color(pal.function)));
			} else if is_kv_lang && (next_char == Some(b'=') || next_char == Some(b':') || (next_char == Some(b' ') && line[i..].trim_start().starts_with('='))) {
				runs.push((start..i, style_color(pal.key)));
			} else if word.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false) {
				runs.push((start..i, style_color(pal.type_name)));
			}
			continue;
		}

		i += 1;
	}

	StyledText::new(line.to_string()).with_highlights(runs)
}

/// Parses inline Markdown spans (`**bold**`, `*italic*`, `` `code` ``, `[label](url)`)
/// into a clean GPUI `StyledText`.
fn render_inline_markdown(text: &str, dark: bool) -> StyledText {
	let pal = palette(dark);
	let mut out = String::with_capacity(text.len());
	let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
	let bytes = text.as_bytes();
	let len = bytes.len();
	let mut i = 0usize;

	while i < len {
		// Inline code `...`
		if bytes[i] == b'`' {
			if let Some(rel_end) = text[i + 1..].find('`') {
				let content = &text[i + 1..i + 1 + rel_end];
				let start = out.len();
				out.push_str(content);
				let end = out.len();
				if start < end {
					runs.push((
						start..end,
						HighlightStyle {
							color: Some(pal.string),
							background_color: Some(pal.inline_code_bg),
							..Default::default()
						},
					));
				}
				i += rel_end + 2;
				continue;
			}
		}

		// Bold **...**
		if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'*' {
			if let Some(rel_end) = text[i + 2..].find("**") {
				let content = &text[i + 2..i + 2 + rel_end];
				let start = out.len();
				out.push_str(content);
				let end = out.len();
				if start < end {
					runs.push((
						start..end,
						HighlightStyle {
							font_weight: Some(FontWeight::BOLD),
							..Default::default()
						},
					));
				}
				i += rel_end + 4;
				continue;
			}
		}

		// Link [label](url)
		if bytes[i] == b'[' {
			if let Some(close_bracket) = text[i + 1..].find("](") {
				let label_start = i + 1;
				let label_end = label_start + close_bracket;
				let url_start = label_end + 2;
				if let Some(close_paren) = text[url_start..].find(')') {
					let label = &text[label_start..label_end];
					let start = out.len();
					out.push_str(label);
					let end = out.len();
					if start < end {
						runs.push((
							start..end,
							HighlightStyle {
								color: Some(pal.keyword),
								underline: Some(UnderlineStyle {
									thickness: px(1.),
									color: Some(pal.keyword),
									wavy: false,
								}),
								..Default::default()
							},
						));
					}
					i = url_start + close_paren + 1;
					continue;
				}
			}
		}

		// Copy next UTF-8 character safely
		if let Some(ch) = text[i..].chars().next() {
			out.push(ch);
			i += ch.len_utf8();
		} else {
			break;
		}
	}

	if out.is_empty() {
		StyledText::new(" ")
	} else {
		StyledText::new(out).with_highlights(runs)
	}
}

/// Renders a Markdown document with native headings, inline formatting, lists,
/// blockquotes, horizontal rules, and syntax-highlighted fenced code blocks.
#[allow(clippy::too_many_arguments)]
pub fn render_markdown_document(
	content: &str,
	dark: bool,
	border_color: Hsla,
	_surface_bg: Hsla,
	code_bg: Hsla,
	dim_color: Hsla,
	fg_color: Hsla,
) -> Div {
	let pal = palette(dark);
	let mut doc = v_flex().w_full().p_4().gap_2p5().text_color(fg_color);

	let lines: Vec<&str> = content.lines().collect();
	let mut idx = 0usize;

	while idx < lines.len() {
		let line = lines[idx];
		let trimmed = line.trim();

		if trimmed.is_empty() {
			idx += 1;
			continue;
		}

		// Fenced code block ```lang
		if let Some(rest) = trimmed.strip_prefix("```") {
			let lang = rest.trim();
			let fake_path = match lang {
				"rust" | "rs" => "snippet.rs",
				"ts" | "tsx" | "typescript" => "snippet.ts",
				"js" | "jsx" | "javascript" => "snippet.js",
				"py" | "python" => "snippet.py",
				"json" => "snippet.json",
				"toml" => "snippet.toml",
				"yaml" | "yml" => "snippet.yml",
				"sh" | "bash" | "zsh" => "snippet.sh",
				_ => "snippet.txt",
			};
			idx += 1;
			let mut code_box = v_flex()
				.w_full()
				.px_3()
				.py_2p5()
				.gap(px(2.))
				.bg(code_bg)
				.border_1()
				.border_color(border_color)
				.rounded(px(5.))
				.text_xs();
			if !lang.is_empty() {
				code_box = code_box.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.pb_1()
						.child(lang.to_string()),
				);
			}
			while idx < lines.len() && !lines[idx].trim().starts_with("```") {
				code_box = code_box.child(highlight_code_line(lines[idx], fake_path, dark));
				idx += 1;
			}
			if idx < lines.len() {
				idx += 1;
			}
			doc = doc.child(code_box);
			continue;
		}

		// Horizontal rule
		if trimmed == "---" || trimmed == "***" || trimmed == "___" {
			doc = doc.child(div().w_full().h(px(1.)).my_1().bg(border_color));
			idx += 1;
			continue;
		}

		// Headings (# .. ####)
		if let Some(h) = trimmed.strip_prefix("#### ") {
			doc = doc.child(div().text_sm().font_semibold().pt_1().child(render_inline_markdown(h, dark)));
			idx += 1;
			continue;
		}
		if let Some(h) = trimmed.strip_prefix("### ") {
			doc = doc.child(div().text_base().font_semibold().pt_1().child(render_inline_markdown(h, dark)));
			idx += 1;
			continue;
		}
		if let Some(h) = trimmed.strip_prefix("## ") {
			doc = doc.child(
				div()
					.w_full()
					.text_lg()
					.font_semibold()
					.pt_2()
					.pb_1()
					.border_b_1()
					.border_color(border_color)
					.child(render_inline_markdown(h, dark)),
			);
			idx += 1;
			continue;
		}
		if let Some(h) = trimmed.strip_prefix("# ") {
			doc = doc.child(
				div()
					.w_full()
					.text_xl()
					.font_bold()
					.pb_1p5()
					.border_b_1()
					.border_color(border_color)
					.child(render_inline_markdown(h, dark)),
			);
			idx += 1;
			continue;
		}

		// Blockquote >
		if let Some(quote) = trimmed.strip_prefix("> ") {
			doc = doc.child(
				div()
					.w_full()
					.pl_3()
					.py_1()
					.border_l_2()
					.border_color(pal.accent)
					.text_sm()
					.text_color(dim_color)
					.child(render_inline_markdown(quote, dark)),
			);
			idx += 1;
			continue;
		}

		// Bullet list item (- , * , + )
		if let Some(item) = trimmed
			.strip_prefix("- ")
			.or_else(|| trimmed.strip_prefix("* "))
			.or_else(|| trimmed.strip_prefix("+ "))
		{
			doc = doc.child(
				h_flex()
					.w_full()
					.items_start()
					.gap_2()
					.pl_2()
					.text_sm()
					.child(div().text_color(pal.accent).child("•"))
					.child(div().flex_1().min_w_0().child(render_inline_markdown(item, dark))),
			);
			idx += 1;
			continue;
		}

		// Numbered list item (e.g. "1. ")
		if let Some((num_part, rest)) = trimmed.split_once(". ") {
			if !num_part.is_empty() && num_part.bytes().all(|b| b.is_ascii_digit()) {
				doc = doc.child(
					h_flex()
						.w_full()
						.items_start()
						.gap_2()
						.pl_2()
						.text_sm()
						.child(div().text_color(dim_color).child(format!("{num_part}.")))
						.child(div().flex_1().min_w_0().child(render_inline_markdown(rest, dark))),
				);
				idx += 1;
				continue;
			}
		}

		// Regular paragraph line
		doc = doc.child(
			div()
				.w_full()
				.text_sm()
				.child(render_inline_markdown(trimmed, dark)),
		);
		idx += 1;
	}

	doc
}
