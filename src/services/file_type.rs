//! Identify pasted text locally and map it to a language in the editor's menu.

use iced::highlighter;
use magika::{Backend, ContentType, Runtime};
use std::sync::{Arc, LazyLock};

// Share the prepared model. Each worker only needs to identify one paste at a time.
static MODEL: LazyLock<Result<Runtime, String>> = LazyLock::new(|| {
    Runtime::builder()
        .with_backend(Backend::Cpu)
        .with_max_batch(1)
        .build()
        .map_err(|error| error.to_string())
});

pub(crate) async fn detect_syntax(text: Arc<String>) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let model = MODEL.as_ref().map_err(Clone::clone)?;
        let result = model
            .session()
            .and_then(|mut session| session.identify_content(text.as_bytes()))
            .map_err(|error| error.to_string())?;
        Ok(syntax_token(result.content_type()))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn syntax_token(content: ContentType) -> Option<String> {
    let info = content.info();
    if !info.is_text || content == ContentType::Txt {
        return None;
    }

    // Prefer the language name for extensionless files and ambiguous suffixes like .m.
    let syntaxes = highlighter::syntaxes();
    if let Some(syntax) = syntaxes
        .iter()
        .find(|syntax| syntax.name.eq_ignore_ascii_case(info.label))
    {
        return Some(syntax.token.clone());
    }

    // Falling back to .pl or .tab would select Perl or Crontab.
    if matches!(content, ContentType::Prolog | ContentType::Mapinfo) {
        return None;
    }
    info.extensions.iter().find_map(|extension| {
        syntaxes
            .iter()
            .find(|syntax| syntax.token.eq_ignore_ascii_case(extension))
            .map(|syntax| syntax.token.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_uses_supported_language_tokens() {
        assert_eq!(syntax_token(ContentType::Cpp).as_deref(), Some("cpp"));
        assert_eq!(syntax_token(ContentType::Matlab).as_deref(), Some("matlab"));
        assert_eq!(syntax_token(ContentType::Makefile).as_deref(), Some("make"));
        assert_eq!(syntax_token(ContentType::Prolog), None);
        assert_eq!(syntax_token(ContentType::Txt), None);
        assert_eq!(syntax_token(ContentType::Png), None);
    }
}
