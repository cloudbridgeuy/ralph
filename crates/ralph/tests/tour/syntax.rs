use super::*;

#[test]
fn inline_story_uses_rust_syntax_and_removed_virtual_lines() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
key(' ')
see('One hint had two jobs')
local probe = [[
local marks = vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})
local focus = false
for _, mark in ipairs(marks) do
  for _, group in ipairs({mark[4].hl_group or '', mark[4].line_hl_group or ''}) do
    if group ~= '' then
      local hl = vim.api.nvim_get_hl(0, {name=group, link=false})
      focus = focus or (mark[2] == 2 and hl.bg ~= nil and hl.fg == nil and not hl.bold)
    end
  end
end
local result = {syntax=vim.bo.syntax, filetype=vim.bo.filetype, keyword=vim.fn.synIDattr(vim.fn.synID(3,13,1),'name'), marks=marks, focus=focus}
vim.fn.writefile({vim.json.encode(result)}, 'probe.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'probe.lua')
key(':luafile probe.lua\r')
local result = read_json('probe.json', 'probe missing')
assert(result.syntax == 'rust', 'Rust syntax not enabled')
assert(result.filetype == '', 'filetype must stay empty')
assert(result.keyword:match('^rust'), 'Rust keyword has no Rust syntax group')
local title, passage, removed = false, false, false
for _, mark in ipairs(result.marks) do
  local detail = mark[4]
  if detail.virt_lines then
    local text = vim.json.encode(detail.virt_lines)
    title = title or (mark[2] == 2 and detail.virt_lines_above and text:find('One hint had two jobs', 1, true) ~= nil)
    passage = passage or (mark[2] == 2 and detail.virt_lines_above and text:find('Press', 1, true) ~= nil)
    removed = removed or (mark[2] == 2 and detail.virt_lines_above and text:find('self.pane.hint.is_some', 1, true) ~= nil)
  end
end
assert(title and passage and removed and result.focus, 'missing inline story, removed lines, or background focus')
local text = settled('One hint had two jobs')
local old = text:find('self.pane.hint.is_some', 1, true)
local new = text:find('self.pane.question_was_relayed', 1, true)
assert(old and new and old < new, 'removed line must precede changed source')
assert(not text:find('self.pane.question_was_relayed', new + 1, true), 'added line duplicated')
"#,
    ).unwrap();
}

#[test]
fn focus_sign_and_dimming_are_visible_only_in_tour() {
    play_sample(BriefNotice::Used, sample_story(), r#"
local probe = [[
local marks = vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})
local signs, dim = 0, 0
for _, mark in ipairs(marks) do
  local detail = mark[4]
  if vim.trim(detail.sign_text or '') == '▏' then assert(mark[2] == 0, 'sign outside quote'); signs = signs + 1 end
  if detail.hl_group == 'TourDim' and (detail.priority or 0) >= 200 then assert(mark[2] >= 1, 'dim overlaps quote'); dim = dim + 1 end
end
vim.fn.writefile({vim.json.encode({signs=signs, dim=dim})}, 'focus.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'focus.lua')
vim.fn.delete('focus.json')
key(':luafile focus.lua\r')
local result = read_json('focus.json', 'focus probe missing')
assert(result.signs == 1 and result.dim > 0, 'focus sign or dim marks missing')
key('\027')
vim.fn.delete('focus.json')
key(':luafile focus.lua\r')
local r = read_json('focus.json', 'exploration probe missing')
wait_for(function()
  return r.signs == 0 and r.dim == 0
end, 'focus marks remain in exploration')
"#).unwrap();
}

fn play_lua(setup: &str, actions: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut evidence = sample_evidence();
    let old = evidence.files[0].path.clone();
    let path = "example.lua";
    evidence.files[0].path = path.into();
    evidence.files[0].before =
        Some("local alpha = 'before'\nseparator_one()\nlocal gamma = 1\n".into());
    evidence.files[0].after =
        Some("local alpha = 'after'\nseparator_one()\nlocal gamma = 2\n".into());
    let mut story = sample_story();
    assert_eq!(story["setup"]["path"], old);
    assert_eq!(story["middle"][0]["path"], old);
    story["setup"]["path"] = json!(path);
    story["middle"][0]["path"] = json!(path);
    story["setup"]["before"]["lines"] = json!(["local alpha = 'before'\n"]);
    story["setup"]["after"]["lines"] = json!(["local alpha = 'after'\n"]);
    story["middle"][0]["before"]["lines"] = json!(["local gamma = 1\n"]);
    story["middle"][0]["after"]["lines"] = json!(["local gamma = 2\n"]);
    play_with_setup(BriefNotice::Used, story, evidence, setup, actions)
}

#[test]
fn treesitter_uses_isolated_parser_and_inherited_query() {
    play_lua(r#"
local site = vim.fn.getcwd() .. '/../isolated-data/site'
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries/lua', 'p')
vim.fn.mkdir(site .. '/queries/parent', 'p')
local parser = vim.api.nvim_get_runtime_file('parser/lua.*', false)[1]
assert(parser, 'bundled Lua parser missing')
assert(vim.uv.fs_copyfile(parser, site .. '/parser/lua.so'))
vim.fn.writefile({'; inherits: parent', '(identifier) @keyword', '(string) @string'}, site .. '/queries/lua/highlights.scm')
vim.fn.writefile({'(identifier) @inherited'}, site .. '/queries/parent/highlights.scm')
"#, r#"
local probe = [[
local active = vim.treesitter.highlighter.active[vim.api.nvim_get_current_buf()] ~= nil
local captures = vim.treesitter.get_captures_at_pos(0, 0, 6)
local names = {}
for _, capture in ipairs(captures) do names[capture.capture] = true end
local colors, distinct = {}, true
for _, name in ipairs({'@keyword', '@type', '@function', '@string'}) do
  local hl = vim.api.nvim_get_hl(0, {name=name, link=false})
  if not hl.fg or colors[hl.fg] then distinct = false else colors[hl.fg] = true end
end
vim.fn.writefile({vim.json.encode({active=active, names=names, distinct=distinct})}, 'treesitter.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'treesitter.lua')
key(':luafile treesitter.lua\r')
local result = read_json('treesitter.json', 'treesitter probe missing')
assert(result.active and result.names.keyword and result.names.inherited and result.distinct, 'parser, inherited query, or capture colors missing')
"#).unwrap();
}

#[test]
fn missing_or_invalid_treesitter_falls_back_to_distinct_syntax_colors() {
    for scenario in [
        "missing_parser",
        "missing_query",
        "broken_parser",
        "broken_query",
        "cycle",
    ] {
        let setup = format!(
            r#"
local site = vim.fn.getcwd() .. '/../isolated-data/site'
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries/lua', 'p')
vim.fn.mkdir('parser', 'p')
vim.fn.mkdir('queries/lua', 'p')
local parser = vim.api.nvim_get_runtime_file('parser/lua.*', false)[1]
assert(parser, 'bundled Lua parser missing')
assert(vim.uv.fs_copyfile(parser, 'parser/lua.so'))
vim.fn.writefile({{'(identifier) @keyword'}}, 'queries/lua/highlights.scm')
local scenario = {scenario:?}
if scenario ~= 'missing_parser' then
  if scenario == 'broken_parser' then
    vim.fn.writefile({{'broken'}}, site .. '/parser/lua.so')
  else
    assert(vim.uv.fs_copyfile(parser, site .. '/parser/lua.so'))
  end
end
if scenario == 'missing_parser' or scenario == 'broken_parser' then vim.fn.writefile({{'(identifier) @keyword'}}, site .. '/queries/lua/highlights.scm') end
if scenario == 'broken_query' then vim.fn.writefile({{'('}}, site .. '/queries/lua/highlights.scm') end
if scenario == 'cycle' then
  vim.fn.mkdir(site .. '/queries/parent', 'p')
  vim.fn.writefile({{'; inherits: parent'}}, site .. '/queries/lua/highlights.scm')
  vim.fn.writefile({{'; inherits: lua'}}, site .. '/queries/parent/highlights.scm')
end
"#
        );
        play_lua(&setup, r#"
local probe = [[
local active = vim.treesitter.highlighter.active[vim.api.nvim_get_current_buf()] ~= nil
local colors, distinct = {}, true
for _, name in ipairs({'Keyword', 'Type', 'Function', 'String'}) do
  local hl = vim.api.nvim_get_hl(0, {name=name, link=false})
  if not hl.fg or colors[hl.fg] then distinct = false else colors[hl.fg] = true end
end
vim.fn.writefile({vim.json.encode({active=active, distinct=distinct, syntax=vim.bo.syntax, messages=vim.api.nvim_exec2('messages', {output=true}).output})}, 'fallback.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'fallback.lua')
key(':luafile fallback.lua\r')
local result = read_json('fallback.json', 'fallback probe missing')
assert(not result.active and result.syntax == 'lua' and result.distinct, 'syntax fallback or colors missing')
assert(not result.messages:match('Error'), 'fallback emitted error')
"#).unwrap();
    }
}

#[test]
fn story_panel_rows_have_bar_and_backgrounds() {
    play_sample(BriefNotice::Used, sample_story(), r#"
local probe = [[
local rows = {}
for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})) do
  for _, line in ipairs(mark[4].virt_lines or {}) do
    local text = ''
    local backgrounds = true
    local foreground
    for _, chunk in ipairs(line) do
      text = text .. chunk[1]
      local hl = vim.api.nvim_get_hl(0, {name=chunk[2] or '', link=false})
      backgrounds = backgrounds and hl.bg ~= nil
      foreground = foreground or hl.fg
    end
    rows[#rows+1] = {text=text, backgrounds=backgrounds, foreground=foreground}
  end
end
vim.fn.writefile({vim.json.encode(rows)}, 'panel.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'panel.lua')
key(':luafile panel.lua\r')
local rows = read_json('panel.json', 'panel probe missing')
local title, passage, removed, passage_fg, removed_fg = false, false, false, nil, nil
for index, row in ipairs(rows) do
  if row.text:find('Escape made a decision disappear', 1, true) then title = row.backgrounds end
  if row.text:find("You're working", 1, true) then passage = row.backgrounds; passage_fg = row.foreground end
  if row.text:find('self.pane.hint = None', 1, true) then removed = true; removed_fg = row.foreground end
  if index == #rows then
    assert(vim.trim(row.text) == '', 'blank row missing before code')
  else
    assert(row.text:sub(1, #'│ ') == '│ ', 'story row missing bar')
    assert(vim.fn.strdisplaywidth(row.text) <= 79, 'panel exceeds width')
  end
end
assert(title and passage and removed and passage_fg and removed_fg and passage_fg ~= removed_fg, 'panel backgrounds or distinct removed line missing')
"#).unwrap();
}

fn play_lua_symlink(scenario: &str) -> Result<(), Box<dyn std::error::Error>> {
    let setup = format!(
        r#"
local data = vim.fn.getcwd() .. '/../isolated-data'
local site = data .. '/site'
local outside = data .. '-other'
local checkout = site .. '/pack/core/opt/nvim-treesitter'
local query = checkout .. '/runtime/queries/lua'
local scenario = {scenario:?}
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries', 'p')
vim.fn.mkdir(query, 'p')
vim.fn.mkdir(outside .. '/queries/lua', 'p')
vim.fn.system({{'git', 'init', '-q', checkout}})
assert(vim.v.shell_error == 0, 'temporary git init failed')
local parser = vim.api.nvim_get_runtime_file('parser/lua.*', false)[1]
assert(parser, 'bundled Lua parser missing')
local parser_target = scenario == 'parser_outside' and outside .. '/lua.so' or site .. '/parser/lua.so'
assert(vim.uv.fs_copyfile(parser, parser_target), 'parser copy failed')
if scenario == 'parser_outside' then
  assert(vim.uv.fs_symlink(parser_target, site .. '/parser/lua.so'), 'parser symlink failed')
end
local query_target = scenario == 'query_outside' and outside .. '/queries/lua' or query
if scenario == 'parser_outside' then
  query_target = site .. '/queries/lua'
  vim.fn.mkdir(query_target, 'p')
else
  assert(vim.uv.fs_symlink(query_target, site .. '/queries/lua'), 'query symlink failed')
end
vim.fn.writefile({{'(identifier) @keyword'}}, query_target .. '/highlights.scm')
"#
    );
    let actions = format!(
        r#"
local probe = [[
local active = vim.treesitter.highlighter.active[vim.api.nvim_get_current_buf()] ~= nil
local names = {{}}
if active then
  for _, capture in ipairs(vim.treesitter.get_captures_at_pos(0, 0, 6)) do names[capture.capture] = true end
end
vim.fn.writefile({{vim.json.encode({{active=active, names=names, syntax=vim.bo.syntax, messages=vim.api.nvim_exec2('messages', {{output=true}}).output}})}}, 'symlink.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'symlink.lua')
key(':luafile symlink.lua\r')
local result = read_json('symlink.json', 'symlink probe missing')
if {scenario:?} == 'inside' then
  assert(result.active, 'in-data checkout query did not activate Tree-sitter')
  assert(result.names.keyword, 'in-data checkout query did not capture alpha at row 0 column 6')
else
  assert(not result.active, 'outside symlink activated Tree-sitter')
  assert(result.syntax == 'lua', 'outside symlink did not fall back to Lua syntax')
  assert(not result.messages:lower():match('error'), 'outside symlink emitted an error: ' .. result.messages)
end
"#
    );
    play_lua(&setup, &actions)
}

#[test]
fn treesitter_accepts_query_symlink_to_checkout_inside_data(
) -> Result<(), Box<dyn std::error::Error>> {
    play_lua_symlink("inside")
}

#[test]
fn treesitter_rejects_query_symlink_outside_data() -> Result<(), Box<dyn std::error::Error>> {
    play_lua_symlink("query_outside")
}

#[test]
fn treesitter_rejects_parser_symlink_outside_data() -> Result<(), Box<dyn std::error::Error>> {
    play_lua_symlink("parser_outside")
}
