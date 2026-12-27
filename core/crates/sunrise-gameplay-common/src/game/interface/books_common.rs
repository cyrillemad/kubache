use sunrise_core::nbt::Tag;
use sunrise_game_data::{scoreboard::json_to_tag, text::Text};
use sunrise_items::{item_data::WrittenBook, items::ItemStack};

/// A writing sheet travels through the standard edit-book packet.
pub fn is_writing_sheet(stack: &ItemStack) -> bool {
    matches!(
        stack
            .custom_data()
            .and_then(|data| data.get(&"kubache_printing:sheet".into())),
        Some(Tag::Int(1) | Tag::Byte(1))
    )
}

/// Never interpret player text as serialized components or events.
fn signed_pages(mut pages: Vec<String>) -> (Vec<String>, Vec<Tag>) {
    if !pages.iter().any(|p| p.contains('§')) {
        return (pages, Vec::new());
    }
    let tags = pages
        .iter_mut()
        .map(|page| {
            // Bound expansion into styled spans even for a modified client.
            if !page.contains('§') || page.matches('§').count() > 32 {
                return Tag::String(page.as_str().into());
            }
            let text = Text::untrusted_legacy(page);
            *page = text.plain();
            json_to_tag(&text.component())
        })
        .collect();
    (pages, tags)
}

impl crate::game::CommonGame<'_> {
    /// Write pages into the book and quill at `slot`, or sign it into a written book by `author`.
    pub fn write_book_with_author(
        &mut self,
        slot: usize,
        pages: Vec<String>,
        title: Option<String>,
        author: String,
    ) {
        let Some(stack) = self
            .stack_in_mut(slot)
            .as_mut()
            .filter(|s| &*s.item == "minecraft:writable_book")
        else {
            return;
        };
        if is_writing_sheet(stack) && pages.len() > 1 {
            return;
        }
        if let Some(title) = title {
            let (pages, page_tags) = signed_pages(pages);
            // `signBook` transmutes the carried stack so name and other components stay intact.
            let mut written = stack.transmute("minecraft:written_book", stack.count);
            let data = written.data_mut();
            data.writable_pages = Vec::new();
            data.writable_filtered = Vec::new();
            data.written = Some(WrittenBook {
                title,
                author,
                generation: 0,
                pages,
                page_tags,
                // Literal pages from `signBook` (`new WrittenBookContent(..., true)`) are resolved.
                resolved: true,
            });
            *stack = written;
        } else {
            let data = stack.data_mut();
            // `updateBookContents`: unfiltered `Filterable` pages while no text filter runs.
            data.writable_filtered = Vec::new();
            data.writable_pages = if pages.iter().all(String::is_empty) {
                Vec::new()
            } else {
                pages
            };
            stack.tidy();
        }
    }
}

#[cfg(test)]
mod printing_tests {
    use super::*;

    #[test]
    fn formatting_keeps_plain_text_and_does_not_accept_events() {
        let (plain, tags) = signed_pages(vec![
            "§lТекст§r! ".into(),
            r#"{"click_event":"literal"}"#.into(),
        ]);
        assert_eq!(plain[0], "Текст! ");
        let spans = sunrise_game_data::component::name_text(&tags[0]).into_spans();
        assert!(spans.iter().any(|s| s.text == "Текст" && s.style.is_bold()));
        assert!(spans.iter().any(|s| s.text == "! " && !s.style.is_bold()));
        assert_eq!(tags[1], Tag::String(plain[1].as_str().into()));
    }
}
