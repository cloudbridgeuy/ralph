use super::*;

#[test]
fn removed_wrapping_preserves_whitespace_and_word_boundaries() {
    let mut evidence = sample_evidence();
    let removed = format!(
        "    alpha  {} {}  尾尾  \n",
        "beta".repeat(17),
        "x".repeat(90)
    );
    evidence.files[0].before = Some(format!(
        "{removed}separator one\n            if self.pane.hint.is_some() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["before"]["lines"] = json!([removed]);
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
local probe = [[
local rows = {}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  for _, line in ipairs(mark[4].virt_lines or {}) do
    if line[2] and line[2][2] == 'TourRemoved' and vim.trim(line[2][1]) ~= 'Removed' then
      rows[#rows+1] = {edge=line[1][1], content=line[2][1], padding=line[3] and line[3][1] or nil}
    end
  end
end
vim.fn.writefile({vim.json.encode(rows)}, 'removed.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'removed.lua')
local all = {}
while true do
  local snapshot = settled(notice)
  vim.fn.delete('removed.json')
  key(':luafile removed.lua\r')
  local rows = read_json('removed.json', 'removed probe missing')
  for _, row in ipairs(rows) do all[#all+1] = row end
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  if not current or current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) ~= nil end, 'next page missing')
end
assert(#all > 1, 'removed text did not wrap')
assert(not all[1].content:find('beta', 1, true), 'word was split instead of wrapping at the space')
local content = ''
for _, row in ipairs(all) do
  assert(row.edge == '│ ', 'removed row edge missing')
  assert(row.padding ~= nil, 'layout padding is not separate')
  assert(vim.fn.strdisplaywidth(row.edge .. row.content .. row.padding) <= 79, 'removed row exceeds width')
  content = content .. row.content
end
assert(content == '-     alpha  ' .. string.rep('beta', 17) .. ' ' .. string.rep('x', 90) .. '  尾尾  ', 'removed text changed during wrapping')
"#).unwrap();
}

#[test]
fn markdown_inline_styles_survive_wrapping() {
    let mut story = sample_story();
    story["setup"]["passage"] = json!(format!(
        "Plain `{} **literal**` and **{}** end.",
        "codeword ".repeat(12),
        "boldword ".repeat(12).trim_end()
    ));
    play_sample(BriefNotice::Used, story, r#"
local probe = [[
local rows = {}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  for _, line in ipairs(mark[4].virt_lines or {}) do
    local chunks = {}
    for _, chunk in ipairs(line) do
      local hl = vim.api.nvim_get_hl(0, {name=chunk[2] or '', link=false})
      chunks[#chunks+1] = {text=chunk[1], fg=hl.fg, bold=hl.bold or false}
    end
    rows[#rows+1] = chunks
  end
end
local colors = {}
for _, name in ipairs({'TourText', 'TourTitle', 'TourHeading', 'TourRemoved'}) do colors[name] = vim.api.nvim_get_hl(0, {name=name, link=false}).fg end
vim.fn.writefile({vim.json.encode({rows=rows, colors=colors})}, 'markdown.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'markdown.lua')
local code, bold, all, code_rows, bold_rows, code_fg = '', '', '', 0, 0, nil
while true do
  local snapshot = settled(notice)
  vim.fn.delete('markdown.json')
  key(':luafile markdown.lua\r')
  local result = read_json('markdown.json', 'probe missing')
  for _, row in ipairs(result.rows) do
    local has_code, has_bold = false, false
    for _, chunk in ipairs(row) do
      all = all .. chunk.text
      if chunk.text:find('codeword', 1, true) or chunk.text:find('**literal**', 1, true) then
        for _, fg in pairs(result.colors) do assert(chunk.fg ~= fg, 'inline code color is not distinct') end
        assert(chunk.fg and (not code_fg or code_fg == chunk.fg), 'inline code colors differ')
        code_fg = chunk.fg
        code = code .. chunk.text
        has_code = true
      end
      if chunk.text:find('boldword', 1, true) then
        assert(chunk.bold, 'bold style missing')
        bold = bold .. chunk.text
        has_bold = true
      end
    end
    if has_code then code_rows = code_rows + 1 end
    if has_bold then bold_rows = bold_rows + 1 end
  end
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  if not current or current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) end, 'next page missing')
end
assert(code_rows > 1 and bold_rows > 1, 'inline styles did not wrap')
assert(code:find('**literal**', 1, true), 'markers inside code changed')
assert(not all:find('`', 1, true), 'code delimiters visible')
assert(not all:find('**boldword', 1, true) and not all:find('boldword**', 1, true), 'bold delimiters visible')
"#).unwrap();
}

#[test]
fn markdown_broken_and_unsupported_syntax_stays_literal() {
    for passage in [
        "Unclosed `code stays literal.",
        "Unclosed **bold stays literal.",
        "Empty `` pair stays literal.",
        "Empty **** pair stays literal.",
        "A stray * marker stays literal.",
        "A stray *** marker stays literal.",
        "# Heading stays literal",
        "An *italic* word stays literal.",
        "A [link](url) stays literal.",
        "| table | cells |",
        "``` fence stays literal",
        "```fenced``` stays literal",
        "  - nested list stays literal",
    ] {
        let mut story = sample_story();
        story["setup"]["passage"] = json!(passage);
        play_sample(
            BriefNotice::Used,
            story,
            &format!(
                "assert(contains({}, settled(notice)), 'literal markup or indentation changed')",
                serde_json::to_string(passage).unwrap()
            ),
        )
        .unwrap();
    }
}

#[test]
fn markdown_paragraphs_lists_and_conclusion_fields() {
    let mut story = sample_story();
    story["setup"]["passage"] = json!(
        "First line.\nSecond line.\n\n- A list item with enough words to wrap across the panel and keep its continuation aligned with the item text."
    );
    story["conclusion"]["now"] = json!("Now has `code`.");
    story["conclusion"]["gap"] = json!("Gap has **bold**.");
    story["conclusion"]["risk"] = json!("Risk has `code`.");
    play_sample(BriefNotice::Used, story, r#"
see('First line.')
see('Second line.')
see('- A list item')
local rows = vim.split(settled(notice), '\n')
local first, second, item
for i, row in ipairs(rows) do
  if row:find('First line.', 1, true) then first = i end
  if row:find('Second line.', 1, true) then second = i end
  if row:find('- A list item', 1, true) then item = i end
end
assert(first and second == first + 1 and item == second + 2, 'paragraph spacing changed')
local start = rows[item]:find('- A list item', 1, true)
assert(rows[item+1] and rows[item+1]:sub(start, start+1) == '  ' and rows[item+1]:sub(start+2, start+2) ~= ' ', 'list continuation is not indented')
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do key(' '); see(title) end
local all = ''
while true do
  local snapshot = settled(notice)
  all = all .. snapshot
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  if not current or current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) end, 'next page missing')
end
assert(all:find('Now has code.', 1, true), 'now formatting missing')
assert(all:find('Gap has bold.', 1, true), 'gap formatting missing')
assert(all:find('Risk has code.', 1, true), 'risk formatting missing')
"#).unwrap();
}

#[test]
fn markdown_non_prose_fields_remain_literal() {
    let mut evidence = sample_evidence();
    let removed = "removed `code` **bold**\n";
    let quote = "quoted `code` **bold**\n";
    evidence.files[0].before = Some(format!(
        "{removed}separator one\n            if self.pane.hint.is_some() {{\n"
    ));
    evidence.files[0].after = Some(format!(
        "{quote}separator one\n            if self.pane.question_was_relayed() {{\n"
    ));
    evidence.logs[0].name = "test `code` **bold**".into();
    let mut story = sample_story();
    story["setup"]["before"]["lines"] = json!([removed]);
    story["setup"]["after"]["lines"] = json!([quote]);
    story["middle"][0]["title"] = json!("Title `code` **bold**");
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
see('removed `code` **bold**')
see('quoted `code` **bold**')
key(' ')
see('Title `code` **bold**')
for _, title in ipairs({'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do key(' '); see(title) end
local found = false
while true do
  local snapshot = settled(notice)
  if contains('test `code` **bold**', snapshot) then found = true end
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  if not current or current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) end, 'next page missing')
end
assert(found, 'test name changed')
"#).unwrap();
}

#[test]
fn markdown_wrap_preserves_exact_width_and_plain_word_breaks() {
    for (passage, first, second) in [
        (format!("{} next", "x".repeat(76)), "x".repeat(76), "next"),
        (
            format!("{} alpha beta", "a".repeat(70)),
            format!("{} alpha", "a".repeat(70)),
            "beta",
        ),
    ] {
        let mut story = sample_story();
        story["setup"]["passage"] = json!(passage);
        let actions = format!(
            r#"
local rows = vim.split(settled(notice), '\n')
local first, second = {}, {}
local found = false
for i, row in ipairs(rows) do
  if row:find(first, 1, true) then found = rows[i+1] and rows[i+1]:find('│ ' .. second, 1, true) ~= nil end
end
assert(found, 'prose wrapped at the wrong position')
"#,
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&second).unwrap()
        );
        play_sample(BriefNotice::Used, story, &actions).unwrap();
    }
}

#[test]
fn markdown_multibyte_style_after_break() {
    markdown_style_case(
        format!("{} `界面`", "界".repeat(38)),
        format!("{}界面", "界".repeat(38)),
        "界面",
        false,
        true,
    )
    .unwrap();
}

#[test]
fn markdown_nested_bold_and_code() {
    for (passage, expected, needle, bold, code) in [
        (
            "Before **`check_layer`** after".into(),
            "Before check_layer after".into(),
            "check_layer",
            true,
            true,
        ),
        (
            "Before **use `check_layer` here** after".into(),
            "Before use check_layer here after".into(),
            "check_layer",
            true,
            true,
        ),
        (
            "Before **use `check_layer` here** after".into(),
            "Before use check_layer here after".into(),
            "here",
            true,
            false,
        ),
        (
            "Before **use `a**b` here** after".into(),
            "Before use a**b here after".into(),
            "a**b",
            true,
            true,
        ),
        (
            "Before `a**b` after".into(),
            "Before a**b after".into(),
            "a**b",
            false,
            true,
        ),
        (
            "Before **unclosed `code` after".into(),
            "Before **unclosed `code` after".into(),
            "code",
            false,
            false,
        ),
        (
            "Before **unclosed `code after**".into(),
            "Before **unclosed `code after**".into(),
            "code",
            false,
            false,
        ),
    ] {
        markdown_style_case(passage, expected, needle, bold, code).unwrap();
    }
}

fn markdown_style_case(
    passage: String,
    expected: String,
    needle: &str,
    bold: bool,
    code: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut story = sample_story();
    story["setup"]["passage"] = json!(passage);
    let actions = format!(
        r#"
local probe = [=[
local rows = {{}}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {{details=true}})) do
  for _, line in ipairs(mark[4].virt_lines or {{}}) do
    local row = {{}}
    for _, chunk in ipairs(line) do
      local hl = vim.api.nvim_get_hl(0, {{name=chunk[2] or '', link=false}})
      row[#row+1] = {{text=chunk[1], fg=hl.fg, bold=hl.bold or false}}
    end
    rows[#rows+1] = row
  end
end
vim.fn.writefile({{vim.json.encode({{rows=rows, code=vim.api.nvim_get_hl(0, {{name='TourCode', link=false}}).fg}})}}, 'nested.json')
]=]
vim.fn.writefile(vim.split(probe, '\n'), 'nested.lua')
key(':luafile nested.lua\r')
local result = read_json('nested.json', 'probe missing')
local text, styles = '', {{}}
for _, row in ipairs(result.rows) do
  for i, chunk in ipairs(row) do
    if i > 1 and i < #row then
      for byte = 1, #chunk.text do styles[#text+byte] = chunk end
      text = text .. chunk.text
    end
  end
end
local expected, needle = {}, {}
local start = text:find(expected, 1, true)
assert(start, 'visible prose changed: ' .. text)
local pos = assert(text:find(needle, start, true))
for i = pos, pos + #needle - 1 do
  assert(styles[i] and styles[i].bold == {}, 'bold style changed')
  assert(styles[i] and (styles[i].fg == result.code) == {}, 'code style changed')
end
"#,
        serde_json::to_string(&expected)?,
        serde_json::to_string(needle)?,
        bold,
        code
    );
    play_sample(BriefNotice::Used, story, &actions)
}
