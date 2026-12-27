use super::*;

#[test]
fn fixed_bar_survives_scrolling_a_long_passage() {
    let mut story = sample_story();
    for field in ["now", "gap", "risk"] {
        story["conclusion"][field] = json!(format!(
            "{}{}",
            "A long passage with many words. ".repeat(18),
            if field == "risk" { "end marker" } else { "" }
        ));
    }
    play_sample(
        BriefNotice::Missing,
        story,
        r#"
local brief = 'No plan file was found, so the story uses the ticket and code.'
local snapshot = settled(notice)
assert(contains(brief, snapshot), 'brief missing from first card')
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do
  key(' ')
  see(title)
end
snapshot = settled('Card page 1 of ')
assert(not contains('Test logs 1, 2', snapshot), 'raw log identifiers shown')
key(string.rep('\027[6~', 6))
see('end marker')
snapshot = settled('Card page ')
assert(contains(notice, snapshot), 'fixed notice disappeared')
assert(contains('crates/ralph/tests/serve_connect/prompt_pane.rs', snapshot) and contains('8418b831', snapshot), 'path or revision disappeared')
assert(contains('Space', snapshot) and contains('b back', snapshot) and not contains('Tab', snapshot), 'keys disappeared')
assert(contains('f.read', snapshot) and contains('received.log', snapshot), 'focused source disappeared')
"#,
    ).unwrap();
}

fn play_paged(actions: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut evidence = sample_evidence();
    let before: Vec<String> = (1..=16).map(|n| format!("removed_{n:02}\n")).collect();
    let after: Vec<String> = (1..=22).map(|n| format!("quote_line_{n:02}\n")).collect();
    evidence.files[0].before = Some(format!(
        "{}separator one\n            if self.pane.hint.is_some() {{\n",
        before.concat()
    ));
    evidence.files[0].after = Some(format!(
        "{}separator one\n            if self.pane.question_was_relayed() {{\n",
        after.concat()
    ));
    let mut story = sample_story();
    story["setup"]["passage"] = json!("A short story about this change.");
    story["setup"]["before"]["lines"] = json!(before);
    story["setup"]["after"]["lines"] = json!(after);
    story["middle"][0]["before"]["first"] = json!(18);
    story["middle"][0]["after"]["first"] = json!(24);
    play_with_evidence(BriefNotice::Used, story, evidence, actions)
}

#[test]
fn long_quotes_leave_at_least_half_the_available_rows_for_story() {
    play_paged(r#"
local rows = vim.split(settled('Card page 1 of '), '\n')
local notice_row
for n, line in ipairs(rows) do if line:find(notice, 1, true) then notice_row = n break end end
assert(notice_row, 'notice missing')
local first_quote
for n, line in ipairs(rows) do if line:find('quote_line_01', 1, true) then first_quote = n break end end
assert(first_quote and first_quote - 1 >= math.ceil((notice_row - 1) / 2), 'story has less than half the available rows')
see('A short story about this change.')
"#).unwrap();
}

#[test]
fn pages_reach_every_removed_and_quote_line_and_page_up_retraces() {
    play_paged(r#"
local pages, removed, quote = {}, {}, {}
local total
local function trimmed(s) return (s:gsub(' +\n', '\n'):gsub('[ \n]+$', '')) end
while true do
  local snapshot = settled('Card page ' .. (#pages + 1) .. ' of ')
  local current, count = snapshot:match('Card page (%d+) of (%d+)')
  assert(current and count, 'page marker missing\n' .. snapshot)
  current, count = tonumber(current), tonumber(count)
  total = total or count
  assert(count == total and current == #pages + 1, 'incorrect page marker\n' .. snapshot)
  assert(contains('Escape made a decision disappear', snapshot), 'title missing\n' .. snapshot)
  pages[#pages + 1] = trimmed(snapshot)
  for n = 1, 16 do if snapshot:find(('removed_%02d'):format(n), 1, true) then removed[n] = true end end
  for n = 1, 22 do if snapshot:find(('quote_line_%02d'):format(n), 1, true) then quote[n] = true end end
  if current == count then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %d'):format(current + 1, count), 1, true) ~= nil end, 'next page missing')
end
for n = 1, 16 do assert(removed[n], 'missing removed line ' .. n) end
for n = 1, 22 do assert(quote[n], 'missing quote line ' .. n) end
key('\027[6~')
key('\027[5~')
wait_for(function() return trimmed(screen()) == pages[#pages - 1] end, 'last PageDown changed page')
for n = #pages - 2, 1, -1 do
  key('\027[5~')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'PageUp did not retrace page ' .. n)
end
"#).unwrap();
}

#[test]
fn narrow_bar_keeps_notice_location_keys_and_page_visible() {
    play_paged(r#"
vim.o.columns = 44
vim.cmd('wincmd =')
assert(vim.fn.jobresize(job, 44, 24) == 1)
wait_for(function() local s = screen():gsub('%s+', ' '); return not contains(notice) and s:find(notice, 1, true) and s:find('Card page 1 of ', 1, true) end, 'resized bar missing')
local s = settled('Card page 1 of '):gsub('%s+', ' ')
for _, text in ipairs({'8418b831', 'crates/ralph/src/chat/pane/run.rs', 'Space', 'Tab', 'q quit'}) do assert(s:find(text, 1, true), 'bar missing ' .. text) end
"#).unwrap();
}

#[test]
fn fitting_card_keeps_story_removed_line_and_code_without_page_marker() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
see('Escape made a decision disappear')
see('self.pane.hint = None;')
see('Event::AskedInReader(kind)')
local snapshot = settled(notice)
assert(not snapshot:match('Card page %d+ of %d+'), 'single page has a marker\n' .. snapshot)
"#,
    )
    .unwrap();
}

#[test]
fn very_small_window_still_shows_story_text() {
    play_paged(
        r#"
vim.o.columns = 44
vim.cmd('wincmd =')
vim.cmd('resize 10')
assert(vim.fn.jobresize(job, 44, 10) == 1)
key('\t')
see('3831ba5b')
see('Escape made a decision disappear')
see('A short story about this change.')
"#,
    )
    .unwrap();
}

#[test]
fn paged_story_shows_removed_label_and_blank_before_code() {
    play_paged(r#"
local seen_label, seen_gap, page = false, false, 1
while true do
  local snapshot = settled('Card page ' .. page .. ' of ')
  local rows = vim.split(snapshot, '\n')
  for n, line in ipairs(rows) do
    if line:find('Removed', 1, true) then seen_label = true end
    if line:find('quote_line_01', 1, true) and n > 1 then
      seen_gap = vim.trim(rows[n-1]) == ''
      assert(contains('Escape made a decision disappear', snapshot), 'title missing on code page\n' .. snapshot)
    end
  end
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  assert(current and total, 'page marker missing\n' .. snapshot)
  page = page + 1
  if current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) ~= nil end, 'next page missing')
end
assert(seen_label and seen_gap, 'removed label or gap missing')
"#).unwrap();
}

#[test]
fn conclusion_sections_have_distinct_standalone_headings() {
    for unknown in [false, true] {
        let mut story = sample_story();
        story["conclusion"]["card"]["passage"] = json!("Brief passage.");
        story["conclusion"]["now"] = json!("Now marker.");
        story["conclusion"]["gap"] = json!("Gap marker.");
        story["conclusion"]["risk"] = json!("Risk marker.");
        if unknown {
            story["conclusion"]["tests"] = json!("unknown");
        }
        play_sample(BriefNotice::Used, story, &r#"
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do key(' '); see(title) end
local probe = [[
local rows = {}
local removed = vim.api.nvim_get_hl(0, {name='TourRemoved', link=false}).fg
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  for _, line in ipairs(mark[4].virt_lines or {}) do
    local text, bg, fg, bold = '', true, nil, false
    for i, chunk in ipairs(line) do
      local hl = vim.api.nvim_get_hl(0, {name=chunk[2] or '', link=false})
      text = text .. chunk[1]
      bg = bg and hl.bg ~= nil
      if i == 2 then fg, bold = hl.fg, hl.bold or false end
    end
    rows[#rows+1] = {text=text, bg=bg, fg=fg, bold=bold, removed=removed}
  end
end
vim.fn.writefile({vim.json.encode(rows)}, 'sections.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'sections.lua')
local found, colors, body = {}, {}, {}
while true do
  local snapshot = settled(notice)
  vim.fn.delete('sections.json')
  key(':luafile sections.lua\r')
  local rows = read_json('sections.json', 'section probe missing')
  if rows[1] then colors.removed = rows[1].removed end
  for i, row in ipairs(rows) do
    local text = vim.trim(row.text:gsub('^│ ', ''))
    if text:find('Passed', 1, true) then body.passed = true end
    if text:find('Tests unknown', 1, true) then body.unknown = true end
    if text:find('Follow the refusal', 1, true) then colors.title = row.fg end
    if text == 'Brief passage.' then colors.text = row.fg end
    for _, heading in ipairs({'Now', 'Tests', 'Not proven', 'Risk'}) do
      if text == heading then
        assert(i > 1 and rows[i-1].text:sub(1, #'│ ') == '│ ' and vim.trim(rows[i-1].text:gsub('^│ ', '')) == '' and rows[i-1].bg, 'heading lacks blank panel row: ' .. heading)
        assert(row.bg and row.bold and row.fg, 'heading style missing: ' .. heading)
        found[#found+1] = heading
        colors.heading = row.fg
      end
    end
  end
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  if not current or current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %s'):format(tonumber(current)+1, total), 1, true) end, 'next page missing')
end
assert(table.concat(found, ',') == 'Now,Tests,Not proven,Risk', 'section headings missing or out of order')
assert(body[EXPECTED_BODY], 'test result body missing')
assert(colors.heading ~= colors.title and colors.heading ~= colors.text and colors.heading ~= colors.removed, 'heading color is not distinct')
"#.replace("EXPECTED_BODY", if unknown { "'unknown'" } else { "'passed'" })).unwrap();
    }
}

#[test]
fn conclusion_pages_keep_sections_and_quotes_together() {
    let mut evidence = sample_evidence();
    let lines: Vec<String> = (1..=22).map(|n| format!("quote_end_{n:02}\n")).collect();
    evidence.files[2].after = Some(format!("separator four\n{}", lines.concat()));
    let mut story = sample_story();
    story["conclusion"]["card"]["after"]["lines"] = json!(lines);
    story["conclusion"]["card"]["passage"] = json!((1..=7)
        .map(|n| format!("{n}{}", "a".repeat(49)))
        .collect::<Vec<_>>()
        .join(" "));
    story["conclusion"]["now"] = json!("nowmarker");
    story["conclusion"]["gap"] = json!("gapmarker");
    story["conclusion"]["risk"] = json!("riskmarker");
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do key(' '); see(title) end
local pages, seen = {}, {}
local function trimmed(s) return (s:gsub(' +\n', '\n'):gsub('[ \n]+$', '')) end
while true do
  local snapshot = settled('Card page ' .. (#pages + 1) .. ' of ')
  local current, total = snapshot:match('Card page (%d+) of (%d+)')
  assert(current and total, 'page marker missing\n' .. snapshot)
  current, total = tonumber(current), tonumber(total)
  assert(current == #pages + 1, 'unexpected page\n' .. snapshot)
  assert(contains('Follow the refusal to the worker', snapshot), 'title missing\n' .. snapshot)
  pages[#pages+1] = trimmed(snapshot)
  local rows = vim.split(snapshot, '\n')
  local panel = {}
  for _, row in ipairs(rows) do
    local text = row:match('│ (.*)')
    if text then panel[#panel+1] = vim.trim(text) end
  end
  assert(#panel > 0 and panel[1] ~= '', 'blank panel at top')
  for i, text in ipairs(panel) do
    if text == 'Now' or text == 'Tests' or text == 'Not proven' or text == 'Risk' then
      assert(panel[i+1] and panel[i+1] ~= '', 'orphan heading: ' .. text)
      seen[text] = true
    end
  end
  for _, marker in ipairs({'nowmarker', 'gapmarker', 'riskmarker', 'Passed'}) do
    if snapshot:find(marker, 1, true) then seen[marker] = true end
  end
  for n = 1, 22 do if snapshot:find(('quote_end_%02d'):format(n), 1, true) then seen[n] = true end end
  for n = 1, 7 do if snapshot:find(n .. string.rep('a', 49), 1, true) then seen['word' .. n] = true end end
  if current == total then break end
  key('\027[6~')
  wait_for(function() return screen():find(('Card page %d of %d'):format(current+1, total), 1, true) ~= nil end, 'next page missing')
end
for _, marker in ipairs({'Now', 'Tests', 'Not proven', 'Risk', 'nowmarker', 'gapmarker', 'riskmarker', 'Passed'}) do assert(seen[marker], 'missing ' .. marker) end
for n = 1, 22 do assert(seen[n], 'missing quote ' .. n) end
for n = 1, 7 do assert(seen['word' .. n], 'missing passage word ' .. n) end
for n = #pages-1, 1, -1 do
  key('\027[5~')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'PageUp did not retrace page ' .. n)
end
"#).unwrap();
}

#[test]
fn space_and_b_traverse_pages_before_cards() {
    play_paged(r#"
local function trimmed(s) return (s:gsub(' +\n', '\n'):gsub('[ \n]+$', '')) end
local pages = {trimmed(settled(notice))}
while not contains('quote_line_22', pages[#pages]) do
  local previous = pages[#pages]
  key('\027[6~')
  wait_for(function() return trimmed(screen()) ~= previous end, 'PageDown did not advance')
  pages[#pages+1] = trimmed(settled(notice))
end
for n = #pages-1, 1, -1 do
  key('\027[5~')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'PageUp did not retrace')
end
for n = 2, #pages do
  key(' ')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'Space skipped page ' .. n)
end
for n = #pages-1, 1, -1 do
  key('b')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'b skipped page ' .. n)
end
for n = 2, #pages do key(' '); wait_for(function() return trimmed(screen()) == pages[n] end, 'Space missed page ' .. n) end
key(' ')
see('One hint had two jobs')
key('b')
wait_for(function() return trimmed(screen()) == pages[#pages] end, 'b did not return to last page')
"#).unwrap();
    play_sample(BriefNotice::Used, sample_story(), r#"
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do key(' '); see(title) end
local function trimmed(s) return (s:gsub(' +\n', '\n'):gsub('[ \n]+$', '')) end
local snapshot = settled(notice)
local current, total = snapshot:match('Card page (%d+) of (%d+)')
if current then
  for n = tonumber(current) + 1, tonumber(total) do
    key('\027[6~')
    snapshot = settled('Card page ' .. n .. ' of ')
  end
end
local before = trimmed(snapshot)
key(' ')
key('b')
wait_for(function() return trimmed(screen()) ~= before end, 'b did not move back')
key(' ')
wait_for(function() return trimmed(screen()) == before end, 'Space changed the final card')
"#).unwrap();
}

#[test]
fn player_shows_new_footer_and_source_labels() {
    play_paged(
        r#"
see('Code matches git. The story is AI-written and may be wrong.')
local snapshot = settled('Card page 1 of ')
local total = tonumber(snapshot:match('Card page 1 of (%d+)'))
assert(total and total > 1, 'page total missing')
see('New version · lines 1-22 · snapshot 8418b831')
see('Tab old/new')
key('\t')
see('Old version · lines 1-16 · snapshot 3831ba5b')
"#,
    )
    .unwrap();
}

#[test]
fn missing_plan_notice_and_single_sided_keys() {
    play_sample(BriefNotice::Missing, sample_story(), r#"
see('No plan file was found, so the story uses the ticket and code.')
see('New version · line 1 · snapshot 8418b831')
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach'}) do key(' '); see(title) end
local snapshot = settled(notice)
assert(not contains('Tab', snapshot), 'single-sided card offers Tab')
"#).unwrap();
}

#[test]
fn very_long_source_line_remains_visible_across_pages() {
    let mut evidence = sample_evidence();
    let line = format!(
        "startmarker{}middlemarker{}endmarker\n",
        "a".repeat(900),
        "b".repeat(900)
    );
    evidence.files[0].after = Some(format!(
        "{line}separator one\n            if self.pane.question_was_relayed() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["after"]["lines"] = json!([line]);
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
see('startmarker')
local seen = {}
for _ = 1, 20 do
  local s = settled(notice)
  for _, marker in ipairs({'middlemarker', 'endmarker'}) do if contains(marker, s) then seen[marker] = true end end
  if seen.middlemarker and seen.endmarker then break end
  key('\027[6~')
end
assert(seen.middlemarker and seen.endmarker, 'long line lost middle or end')
"#).unwrap();
}

#[test]
fn source_line_wraps_without_losing_its_end() {
    let mut evidence = sample_evidence();
    let line = format!("wrapstart{}wrapend\n", "x".repeat(100));
    evidence.files[0].after = Some(format!(
        "{line}separator one\n            if self.pane.question_was_relayed() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["after"]["lines"] = json!([line]);
    play_with_evidence(
        BriefNotice::Used,
        story,
        evidence,
        r#"
see('wrapstart')
see('wrapend')
"#,
    )
    .unwrap();
}

#[test]
fn highlighted_source_wraps_at_words_without_losing_characters() {
    let mut evidence = sample_evidence();
    let line = format!(
        "let wrapx = \"{}界界  intactwordmarker  {} endmarker\";\n",
        "a".repeat(48),
        "z".repeat(90)
    );
    evidence.files[0].after = Some(format!(
        "{line}separator one\n            if self.pane.question_was_relayed() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["after"]["lines"] = json!([line]);
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
local snapshot = settled(notice)
assert(contains('intactwordmarker', snapshot), 'word split across source rows\n' .. snapshot)
assert(contains('▏', snapshot), 'quote gutter missing')
local probe = [[
local first, rest = nil, {}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  if mark[2] == 0 then
    local detail = mark[4]
    if detail.virt_text and detail.virt_text_pos == 'overlay' then first = detail.virt_text end
    if not detail.virt_lines_above then
      for _, line in ipairs(detail.virt_lines or {}) do rest[#rest+1] = line end
    end
  end
end
local rows = first and {first} or {}
for _, line in ipairs(rest) do rows[#rows+1] = line end
for _, row in ipairs(rows) do
  for _, chunk in ipairs(row) do
    local ok, hl = pcall(vim.api.nvim_get_hl, 0, {name=chunk[2] or '', link=false})
    chunk[3] = ok and hl or {}
  end
end
vim.fn.writefile({vim.json.encode(rows)}, 'wrapped.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'wrapped.lua')
key(':luafile wrapped.lua\r')
local rows = read_json('wrapped.json', 'wrapped source probe missing')
assert(#rows >= 3, 'wrapped source rows missing')
local text, colored = '', false
for _, row in ipairs(rows) do
  local width = 0
  for i, chunk in ipairs(row) do
    local hl = chunk[3]
    assert(hl.bg ~= nil, 'source background missing')
    if i < #row or chunk[2] ~= 'TourFocus' then
      text = text .. chunk[1]
      colored = colored or hl.fg ~= nil
    end
    width = width + vim.fn.strdisplaywidth(chunk[1])
  end
  assert(width == 74, 'incorrect source row width: ' .. width)
end
assert(colored, 'syntax color missing')
assert(text == 'let wrapx = "' .. string.rep('a', 48) .. '界界  intactwordmarker  ' .. string.rep('z', 90) .. ' endmarker";', 'source characters changed: ' .. text)
"#).unwrap();
}

#[test]
fn removed_heading_moves_with_first_removed_line() {
    let mut evidence = sample_evidence();
    let before: Vec<String> = (1..=2).map(|n| format!("removed_boundary_{n}\n")).collect();
    let after: Vec<String> = (1..=7).map(|n| format!("quote_boundary_{n}\n")).collect();
    evidence.files[0].before = Some(format!(
        "{}separator one\n            if self.pane.hint.is_some() {{\n",
        before.concat()
    ));
    evidence.files[0].after = Some(format!(
        "{}separator one\n            if self.pane.question_was_relayed() {{\n",
        after.concat()
    ));
    let mut story = sample_story();
    story["setup"]["before"]["lines"] = json!(before);
    story["setup"]["after"]["lines"] = json!(after);
    story["middle"][0]["before"]["first"] = json!(4);
    story["middle"][0]["after"]["first"] = json!(9);
    story["setup"]["passage"] = json!((1..=8)
        .map(|n| format!("{n}{}", "a".repeat(49)))
        .collect::<Vec<_>>()
        .join(" "));
    play_with_evidence(BriefNotice::Missing, story, evidence, r#"
local first = settled('Card page 1 of ')
assert(not contains('Removed', first), 'removed heading stranded on first page\n' .. first)
key('\027[6~')
local second = settled('Card page 2 of ')
assert(contains('Removed', second) and contains('removed_boundary_1', second), 'removed heading separated from text\n' .. second)
"#).unwrap();
}

#[test]
fn highlighted_wrap_discards_boundary_separators_but_preserves_indentation() {
    let mut evidence = sample_evidence();
    let line = format!("  {}  nextwordmarker\n", "a".repeat(72));
    evidence.files[0].after = Some(format!(
        "{line}separator one\n            if self.pane.question_was_relayed() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["after"]["lines"] = json!([line]);
    play_with_evidence(BriefNotice::Used, story, evidence, r#"
local snapshot = settled(notice)
assert(contains('nextwordmarker', snapshot), 'wrapped word missing\n' .. snapshot)
local probe = [[
local first, rest = nil, {}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  if mark[2] == 0 then
    local detail = mark[4]
    if detail.virt_text and detail.virt_text_pos == 'overlay' then first = detail.virt_text end
    if not detail.virt_lines_above then
      for _, row in ipairs(detail.virt_lines or {}) do rest[#rest+1] = row end
    end
  end
end
local rows = first and {first} or {}
for _, row in ipairs(rest) do rows[#rows+1] = row end
vim.fn.writefile({vim.json.encode(rows)}, 'boundary.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'boundary.lua')
key(':luafile boundary.lua\r')
local rows = read_json('boundary.json', 'boundary probe missing')
local text = {}
for _, row in ipairs(rows) do
  local parts = {}
  for i, chunk in ipairs(row) do
    if i < #row or chunk[2] ~= 'TourFocus' then parts[#parts+1] = chunk[1] end
  end
  text[#text+1] = table.concat(parts)
end
assert(text[1] == '  ' .. string.rep('a', 72), 'initial indentation or first word changed')
assert(text[2] == 'nextwordmarker', 'boundary separators or wrapped text changed: ' .. (text[2] or 'missing'))
"#).unwrap();
}

#[test]
fn removed_heading_stays_with_wrapped_text_at_80_by_24() {
    let mut evidence = sample_evidence();
    let line = format!("previous_setting {}\n", "value ".repeat(20));
    evidence.files[0].before = Some(format!(
        "{line}separator one\n            if self.pane.hint.is_some() {{\n"
    ));
    let mut story = sample_story();
    story["setup"]["before"]["lines"] = json!([line]);
    story["setup"]["passage"] = json!((1..=14)
        .map(|n| format!("Passage row {n}."))
        .collect::<Vec<_>>()
        .join("\n"));
    play_with_evidence(BriefNotice::Missing, story, evidence, r#"
vim.o.columns = 80
vim.o.lines = math.max(vim.o.lines, 25)
vim.cmd('wincmd =')
vim.cmd('resize 24')
assert(vim.fn.jobresize(job, 80, 24) == 1)
local width, height = vim.api.nvim_win_get_width(0), vim.api.nvim_win_get_height(0)
assert(width == 80 and height == 24, ('window %dx%d'):format(width, height))
local pty = vim.api.nvim_get_chan_info(job).pty
local size = vim.trim(vim.fn.system('stty size < ' .. vim.fn.shellescape(pty)))
assert(size == '24 80', 'PTY rows and columns: ' .. size)
local first = settled('Card page 1 of ')
assert(not contains('Removed', first), 'removed heading stranded on first page\n' .. first)
key('\027[6~')
local second = settled('Card page 2 of ')
assert(contains('Removed', second) and contains('previous_setting', second), 'removed heading separated from text\n' .. second)
"#).unwrap();
}
