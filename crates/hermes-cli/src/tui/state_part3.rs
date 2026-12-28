#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InputVisualLine {
    start: usize,
    end: usize,
}

impl TuiState {
    /// Update auto-completion suggestions based on current input.
    #[cfg(test)]
    fn update_completions(&mut self) {
        self.update_completions_for_app(None);
    }

    fn update_completions_for_app(&mut self, app: Option<&App>) {
        if self.input.starts_with('/') {
            self.completions = match app {
                Some(app) => commands::autocomplete_contextual_for_app(&self.input, app),
                None => commands::autocomplete_contextual(&self.input),
            };
            self.completion_index = None;
        } else {
            self.completions.clear();
            self.completion_index = None;
        }
    }

    fn refresh_completions(&mut self) {
        self.refresh_completions_for_app(None);
    }

    fn refresh_completions_for_app(&mut self, app: Option<&App>) {
        if self.input.starts_with('/') {
            self.update_completions_for_app(app);
        } else {
            self.completions.clear();
            self.completion_index = None;
        }
    }

    fn clamp_char_boundary(input: &str, cursor_byte: usize) -> usize {
        let mut clamped = cursor_byte.min(input.len());
        while clamped > 0 && !input.is_char_boundary(clamped) {
            clamped = clamped.saturating_sub(1);
        }
        clamped
    }

    fn cursor_row_col(input: &str, cursor_byte: usize) -> (usize, usize) {
        let clamped = Self::clamp_char_boundary(input, cursor_byte);
        let before = &input[..clamped];
        let row = before.bytes().filter(|b| *b == b'\n').count();
        let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let col = UnicodeWidthStr::width(&input[line_start..clamped]);
        (row, col)
    }

    fn composer_visual_lines(input: &str, width: usize) -> Vec<InputVisualLine> {
        let width = width.max(1);
        let mut lines = Vec::new();
        let mut logical_start = 0usize;
        loop {
            let logical_end = input[logical_start..]
                .find('\n')
                .map(|offset| logical_start + offset)
                .unwrap_or(input.len());
            Self::wrap_logical_line(input, logical_start, logical_end, width, &mut lines);
            if logical_end == input.len() {
                break;
            }
            logical_start = logical_end + 1;
        }
        if lines.is_empty() {
            lines.push(InputVisualLine { start: 0, end: 0 });
        }
        lines
    }

    fn wrap_logical_line(
        input: &str,
        start: usize,
        end: usize,
        width: usize,
        lines: &mut Vec<InputVisualLine>,
    ) {
        let line = &input[start..end];
        if line.is_empty() {
            lines.push(InputVisualLine { start, end });
            return;
        }
        let mut tokens: Vec<(usize, usize, usize, bool)> = Vec::new();
        for (offset, grapheme) in line.grapheme_indices(true) {
            let token_start = start + offset;
            let token_end = token_start + grapheme.len();
            let token_width = UnicodeWidthStr::width(grapheme);
            let whitespace = grapheme.chars().all(char::is_whitespace);
            if let Some(last) = tokens.last_mut() {
                if last.3 == whitespace {
                    last.1 = token_end;
                    last.2 += token_width;
                    continue;
                }
            }
            tokens.push((token_start, token_end, token_width, whitespace));
        }

        let mut current_start = start;
        let mut current_end = start;
        let mut current_width = 0usize;
        let mut has_line = false;
        for (token_start, token_end, token_width, whitespace) in tokens {
            if whitespace {
                for (offset, grapheme) in input[token_start..token_end].grapheme_indices(true) {
                    let g_start = token_start + offset;
                    let g_end = g_start + grapheme.len();
                    let g_width = UnicodeWidthStr::width(grapheme);
                    if has_line && current_width + g_width > width {
                        lines.push(InputVisualLine {
                            start: current_start,
                            end: g_start,
                        });
                        has_line = false;
                        current_width = 0;
                    }
                    if !has_line {
                        current_start = g_start;
                        has_line = true;
                    }
                    current_end = g_end;
                    current_width += g_width;
                }
                continue;
            }
            if has_line && current_width + token_width <= width {
                current_end = token_end;
                current_width += token_width;
                continue;
            }
            if has_line {
                lines.push(InputVisualLine {
                    start: current_start,
                    end: current_end,
                });
                has_line = false;
                current_width = 0;
            }
            if token_width <= width {
                current_start = token_start;
                current_end = token_end;
                current_width = token_width;
                has_line = true;
                continue;
            }
            for (offset, grapheme) in input[token_start..token_end].grapheme_indices(true) {
                let g_start = token_start + offset;
                let g_end = g_start + grapheme.len();
                let g_width = UnicodeWidthStr::width(grapheme);
                if has_line && current_width + g_width > width {
                    lines.push(InputVisualLine {
                        start: current_start,
                        end: g_start,
                    });
                    has_line = false;
                    current_width = 0;
                }
                if !has_line {
                    current_start = g_start;
                    has_line = true;
                }
                current_end = g_end;
                current_width += g_width;
            }
        }
        if has_line {
            lines.push(InputVisualLine {
                start: current_start,
                end: current_end,
            });
        }
    }

    fn composer_visual_line_count(input: &str, width: usize) -> usize {
        Self::composer_visual_lines(input, width).len().max(1)
    }

    fn composer_cursor_screen_row_col(
        input: &str,
        cursor_byte: usize,
        width: usize,
    ) -> (usize, usize) {
        let clamped = Self::clamp_char_boundary(input, cursor_byte);
        let lines = Self::composer_visual_lines(input, width);
        let mut row = 0usize;
        for (idx, line) in lines.iter().enumerate() {
            if line.start <= clamped {
                row = idx;
            } else {
                break;
            }
        }
        let line = lines[row];
        let upto = clamped.min(line.end).max(line.start);
        (row, UnicodeWidthStr::width(&input[line.start..upto]))
    }

    fn composer_wrapped_lines(&self, width: usize) -> Vec<Line<'static>> {
        if self.input.is_empty() {
            return vec![Line::from(String::new())];
        }
        Self::composer_visual_lines(&self.input, width)
            .into_iter()
            .map(|line| Line::from(self.input[line.start..line.end].to_string()))
            .collect()
    }

    fn row_col_to_byte_offset(input: &str, row: usize, col: usize) -> usize {
        let mut current_row = 0usize;
        let mut line_start = 0usize;
        for (idx, ch) in input.char_indices() {
            if current_row == row {
                break;
            }
            if ch == '\n' {
                current_row += 1;
                line_start = idx + ch.len_utf8();
            }
        }
        if current_row < row {
            line_start = input.len();
        }
        let line_end = input[line_start..]
            .find('\n')
            .map(|i| line_start + i)
            .unwrap_or(input.len());
        let mut byte = line_start;
        let mut display_col = 0usize;
        for (idx, ch) in input[line_start..line_end].char_indices() {
            if display_col >= col {
                return line_start + idx;
            }
            display_col += UnicodeWidthChar::width(ch).unwrap_or(0);
            byte = line_start + idx + ch.len_utf8();
        }
        byte.min(line_end)
    }

    fn apply_timestamps_command(&mut self, args: &[String]) -> (String, Option<bool>) {
        let mode = args.first().map(|value| value.trim().to_ascii_lowercase());
        let persist = match mode.as_deref() {
            None | Some("") | Some("toggle") => {
                self.show_timestamps = !self.show_timestamps;
                Some(self.show_timestamps)
            }
            Some("on") | Some("true") | Some("yes") => {
                self.show_timestamps = true;
                Some(true)
            }
            Some("off") | Some("false") | Some("no") => {
                self.show_timestamps = false;
                Some(false)
            }
            Some("status") | Some("show") => None,
            Some(_) => {
                self.status_message = "Usage: /timestamps [on|off|toggle|status]".to_string();
                return (self.status_message.clone(), None);
            }
        };
        self.status_message = if self.show_timestamps {
            "Timestamps visible".to_string()
        } else {
            "Timestamps hidden".to_string()
        };
        (self.status_message.clone(), persist)
    }

    fn move_cursor_left(&mut self) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        self.cursor_position = self.prev_grapheme_start(at);
    }

    fn move_cursor_right(&mut self) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        self.cursor_position = self.next_grapheme_end(at);
    }

    fn prev_grapheme_start(&self, at: usize) -> usize {
        self.input[..at]
            .grapheme_indices(true)
            .next_back()
            .map(|(idx, _)| idx)
            .unwrap_or(0)
    }

    fn next_grapheme_end(&self, at: usize) -> usize {
        self.input[at..]
            .grapheme_indices(true)
            .next()
            .map(|(_, grapheme)| at + grapheme.len())
            .unwrap_or(at)
    }

    fn move_cursor_vertical(&mut self, delta: isize) {
        let (row, col) = Self::cursor_row_col(&self.input, self.cursor_position);
        let next_row = if delta.is_negative() {
            row.saturating_sub(delta.unsigned_abs())
        } else {
            row.saturating_add(delta as usize)
        };
        self.cursor_position = Self::row_col_to_byte_offset(&self.input, next_row, col);
    }

    fn delete_before_cursor(&mut self) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        let previous = self.prev_grapheme_start(at);
        if previous < at {
            self.input.replace_range(previous..at, "");
            self.cursor_position = previous;
        }
    }

    fn delete_after_cursor(&mut self) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        let next = self.next_grapheme_end(at);
        if next > at {
            self.input.replace_range(at..next, "");
            self.cursor_position = at;
        }
    }

    fn insert_char_at_cursor(&mut self, ch: char) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        self.input.insert(at, ch);
        self.cursor_position = at + ch.len_utf8();
    }

    fn move_cursor_to_line_start(&mut self) {
        let (row, _) = Self::cursor_row_col(&self.input, self.cursor_position);
        self.cursor_position = Self::row_col_to_byte_offset(&self.input, row, 0);
    }

    fn move_cursor_to_line_end(&mut self) {
        let (row, _) = Self::cursor_row_col(&self.input, self.cursor_position);
        self.cursor_position = Self::row_col_to_byte_offset(&self.input, row, usize::MAX);
    }

    fn apply_editor_input(&mut self, key: KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        match key.code {
            KeyCode::Char(ch)
                if !key.modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) =>
            {
                self.insert_char_at_cursor(ch);
            }
            KeyCode::Backspace => self.delete_before_cursor(),
            KeyCode::Delete => self.delete_after_cursor(),
            KeyCode::Left => self.move_cursor_left(),
            KeyCode::Right => self.move_cursor_right(),
            KeyCode::Up => self.move_cursor_vertical(-1),
            KeyCode::Down => self.move_cursor_vertical(1),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_cursor_to_line_start();
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_cursor_to_line_end();
            }
            _ => {}
        }
    }

    fn insert_newline_at_cursor(&mut self) {
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        self.input.insert(at, '\n');
        self.cursor_position = at.saturating_add(1);
    }

    fn insert_paste_at_cursor(&mut self, pasted: &str) {
        let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.is_empty() {
            return;
        }
        let at = Self::clamp_char_boundary(&self.input, self.cursor_position);
        self.input.insert_str(at, &normalized);
        self.cursor_position = at.saturating_add(normalized.len());
        self.selection_anchor = None;
        self.refresh_completions();
    }

    fn move_cursor_word_left(&mut self) {
        if self.cursor_position == 0 || self.input.is_empty() {
            self.cursor_position = 0;
            return;
        }
        let chars: Vec<(usize, char)> = self.input.char_indices().collect();
        let mut idx = chars
            .iter()
            .position(|(byte, _)| *byte >= self.cursor_position)
            .unwrap_or(chars.len());
        if idx > 0 && chars[idx - 1].1.is_whitespace() {
            while idx > 0 && chars[idx - 1].1.is_whitespace() {
                idx -= 1;
            }
        }
        while idx > 0 && !chars[idx - 1].1.is_whitespace() {
            idx -= 1;
        }
        self.cursor_position = chars.get(idx).map(|(b, _)| *b).unwrap_or(0);
    }

    fn move_cursor_word_right(&mut self) {
        if self.input.is_empty() {
            self.cursor_position = 0;
            return;
        }
        let chars: Vec<(usize, char)> = self.input.char_indices().collect();
        let mut idx = chars
            .iter()
            .position(|(byte, _)| *byte > self.cursor_position)
            .unwrap_or(chars.len());
        while idx < chars.len() && chars[idx].1.is_whitespace() {
            idx += 1;
        }
        while idx < chars.len() && !chars[idx].1.is_whitespace() {
            idx += 1;
        }
        self.cursor_position = if idx >= chars.len() {
            self.input.len()
        } else {
            chars[idx].0
        };
    }

    fn move_completion_selection(&mut self, delta: isize) {
        if self.completions.is_empty() {
            self.completion_index = None;
            return;
        }
        let len = self.completions.len() as isize;
        let current = self.completion_index.unwrap_or(0) as isize;
        let mut next = current + delta;
        while next < 0 {
            next += len;
        }
        next %= len;
        self.completion_index = Some(next as usize);
    }

    fn accept_completion(&mut self) {
        let chosen = self
            .completion_index
            .and_then(|idx| self.completions.get(idx))
            .or_else(|| self.completions.first());
        if let Some(text) = chosen {
            self.input = text.clone();
            self.cursor_position = self.input.len();
        }
    }

    /// Get the spinner character for the current frame.
    pub fn spinner_char(&self) -> char {
        const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        SPINNER[self.spinner_frame % SPINNER.len()]
    }

    /// Advance the spinner frame.
    pub fn tick_spinner(&mut self) {
        self.spinner_frame = self.spinner_frame.wrapping_add(1);
    }

    pub fn tick_pet(&mut self) {
        self.pet_frame = self.pet_frame.wrapping_add(1);
    }
}
