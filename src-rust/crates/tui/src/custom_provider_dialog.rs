// custom_provider_dialog.rs — Modal dialog for entering a custom provider ID, URL, and API key.
//
// Collects provider name/id, base URL, and API key for custom OpenAI-compatible
// providers used by /connect.

use ratatui::layout::Rect;
use ratatui::prelude::Stylize;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::overlays::{centered_rect, render_dark_overlay, render_dialog_bg, CLAURST_PANEL_BG};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomProviderField {
    Name,
    Url,
    ApiKey,
}

pub struct CustomProviderDialogState {
    pub visible: bool,
    pub name_input: String,
    pub url_input: String,
    pub api_key_input: String,
    pub active_field: CustomProviderField,
}

impl Default for CustomProviderDialogState {
    fn default() -> Self {
        Self::new()
    }
}

impl CustomProviderDialogState {
    pub fn new() -> Self {
        Self {
            visible: false,
            name_input: String::new(),
            url_input: String::new(),
            api_key_input: String::new(),
            active_field: CustomProviderField::Name,
        }
    }

    pub fn open(
        &mut self,
        provider_id: String,
        _provider_name: String,
        current_url: Option<String>,
    ) {
        self.visible = true;
        self.name_input = if provider_id.is_empty() || provider_id == "custom-openai" {
            "custom-openai".to_string()
        } else {
            provider_id
        };
        self.url_input = current_url.unwrap_or_default();
        self.api_key_input.clear();
        self.active_field = if self.url_input.is_empty() {
            CustomProviderField::Url
        } else {
            CustomProviderField::Name
        };
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.name_input.clear();
        self.url_input.clear();
        self.api_key_input.clear();
        self.active_field = CustomProviderField::Name;
    }

    pub fn move_next_field(&mut self) {
        self.active_field = match self.active_field {
            CustomProviderField::Name => CustomProviderField::Url,
            CustomProviderField::Url => CustomProviderField::ApiKey,
            CustomProviderField::ApiKey => CustomProviderField::Name,
        };
    }

    pub fn move_prev_field(&mut self) {
        self.active_field = match self.active_field {
            CustomProviderField::Name => CustomProviderField::ApiKey,
            CustomProviderField::Url => CustomProviderField::Name,
            CustomProviderField::ApiKey => CustomProviderField::Url,
        };
    }

    pub fn insert_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        match self.active_field {
            CustomProviderField::Name => {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                    self.name_input.push(c.to_ascii_lowercase());
                }
            }
            CustomProviderField::Url => self.url_input.push(c),
            CustomProviderField::ApiKey => self.api_key_input.push(c),
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        for c in s.chars() {
            if c != '\n' && c != '\r' {
                self.insert_char(c);
            }
        }
    }

    pub fn backspace(&mut self) {
        match self.active_field {
            CustomProviderField::Name => {
                self.name_input.pop();
            }
            CustomProviderField::Url => {
                self.url_input.pop();
            }
            CustomProviderField::ApiKey => {
                self.api_key_input.pop();
            }
        }
    }

    pub fn can_submit(&self) -> bool {
        !self.name_input.trim().is_empty() && !self.url_input.trim().is_empty()
    }

    pub fn take_values(&mut self) -> (String, String, String) {
        let name = if self.name_input.trim().is_empty() {
            "custom-openai".to_string()
        } else {
            self.name_input.trim().to_string()
        };
        let url = self.url_input.trim().to_string();
        let api_key = self.api_key_input.trim().to_string();
        self.close();
        (name, url, api_key)
    }
}

pub fn render_custom_provider_dialog(
    frame: &mut Frame,
    state: &CustomProviderDialogState,
    area: Rect,
) {
    if !state.visible {
        return;
    }

    let pink = Color::Rgb(233, 30, 99);
    let dim = Color::Rgb(90, 90, 90);
    let muted = Color::Rgb(180, 180, 180);
    let dialog_bg = CLAURST_PANEL_BG;

    render_dark_overlay(frame, area);

    let width = 76u16.min(area.width.saturating_sub(4));
    let height = 17u16;
    let dialog_area = centered_rect(width, height, area);
    render_dialog_bg(frame, dialog_area);

    let inner = Rect {
        x: dialog_area.x + 1,
        y: dialog_area.y + 1,
        width: dialog_area.width.saturating_sub(2),
        height: dialog_area.height.saturating_sub(2),
    };

    let title_text = "Connect Custom OpenAI-Compatible";
    let title_pad = inner.width.saturating_sub(title_text.len() as u16 + 5) as usize;

    let name_style = if state.active_field == CustomProviderField::Name {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::White)
    };
    let url_style = if state.active_field == CustomProviderField::Url {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::White)
    };
    let key_style = if state.active_field == CustomProviderField::ApiKey {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::White)
    };

    let name_text = if state.name_input.is_empty() {
        "custom-openai".to_string()
    } else {
        state.name_input.clone()
    };

    let url_text = if state.url_input.is_empty() {
        "https://your-openai-compatible-endpoint/v1".to_string()
    } else {
        state.url_input.clone()
    };

    let masked_key = if state.api_key_input.is_empty() {
        "paste your API key here (or leave empty for local)...".to_string()
    } else {
        let chars: Vec<char> = state.api_key_input.chars().collect();
        if chars.len() <= 4 {
            state.api_key_input.clone()
        } else {
            let visible: String = chars[chars.len() - 4..].iter().collect();
            format!("{}{}", "•".repeat(chars.len() - 4), visible)
        }
    };

    let confirm_hint = if state.can_submit() {
        " enter confirm"
    } else if state.name_input.trim().is_empty() {
        " fill Provider Name"
    } else {
        " fill URL field"
    };

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(
            format!(" {}", title_text),
            Style::default().fg(pink).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{:>width$}", "esc ", width = title_pad),
            Style::default().fg(dim),
        ),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled(
        " Provider Name / ID:",
        Style::default().fg(muted),
    )]));
    lines.push(Line::from(vec![
        Span::styled(format!(" {}", name_text), name_style),
        Span::styled(
            if state.active_field == CustomProviderField::Name {
                "_"
            } else {
                ""
            },
            Style::default().fg(pink),
        ),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled(
        " URL:",
        Style::default().fg(muted),
    )]));
    lines.push(Line::from(vec![
        Span::styled(format!(" {}", url_text), url_style),
        Span::styled(
            if state.active_field == CustomProviderField::Url {
                "_"
            } else {
                ""
            },
            Style::default().fg(pink),
        ),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![Span::styled(
        " API Key:",
        Style::default().fg(muted),
    )]));
    lines.push(Line::from(vec![
        Span::styled(format!(" {}", masked_key), key_style),
        Span::styled(
            if state.active_field == CustomProviderField::ApiKey {
                "_"
            } else {
                ""
            },
            Style::default().fg(pink),
        ),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" tab / ↑↓", Style::default().fg(dim)),
        Span::styled(" switch field  ", Style::default().fg(dim)),
        Span::styled(confirm_hint, Style::default().fg(dim)),
    ]));

    let para = Paragraph::new(lines).bg(dialog_bg);
    frame.render_widget(para, inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_custom_provider_dialog_lifecycle() {
        let mut state = CustomProviderDialogState::new();
        assert!(!state.visible);
        assert_eq!(state.active_field, CustomProviderField::Name);

        state.open(
            "ninerouter".to_string(),
            "ninerouter".to_string(),
            Some("https://api.bobbyunknown.me/v1".to_string()),
        );
        assert!(state.visible);
        assert_eq!(state.name_input, "ninerouter");
        assert_eq!(state.url_input, "https://api.bobbyunknown.me/v1");
        assert!(state.can_submit());

        state.move_next_field();
        assert_eq!(state.active_field, CustomProviderField::Url);
        state.move_next_field();
        assert_eq!(state.active_field, CustomProviderField::ApiKey);
        state.insert_str("sk-12345678");
        assert_eq!(state.api_key_input, "sk-12345678");

        let (name, url, key) = state.take_values();
        assert_eq!(name, "ninerouter");
        assert_eq!(url, "https://api.bobbyunknown.me/v1");
        assert_eq!(key, "sk-12345678");
        assert!(!state.visible);
    }

    #[test]
    fn test_custom_provider_dialog_render() {
        let mut state = CustomProviderDialogState::new();
        state.open(
            "custom-openai".to_string(),
            "Custom OpenAI".to_string(),
            None,
        );
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_custom_provider_dialog(f, &state, f.area());
            })
            .unwrap();
    }
}
