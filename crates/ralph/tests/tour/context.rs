use super::*;

#[test]
fn changed_files_sidebar_tracks_card_and_exploration() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
local narrow = settled(notice)
assert(not contains('Changed files', narrow), 'sidebar visible at 80 columns\n' .. narrow)
vim.o.columns = 120
vim.o.lines = 45
vim.cmd('wincmd =')
vim.cmd('resize 44')
assert(vim.fn.jobresize(job, 120, 44) == 1)
local wide = settled('Changed files')
for _, tail in ipairs({'run.rs', 'machine.rs', 'prompt_pane.rs'}) do
  assert(contains(tail, wide), 'sidebar missing ' .. tail .. '\n' .. wide)
end
assert(wide:match('› [^\n]*run%.rs'), 'current file marker missing\n' .. wide)
key(' ')
key(' ')
local next_card = settled('Tell the pane where to look')
assert(next_card:match('› [^\n]*machine%.rs'), 'sidebar did not follow card\n' .. next_card)
key('\027')
local exploring = settled('Esc return')
assert(contains('Changed files', exploring), 'sidebar disappeared in exploration\n' .. exploring)
key(':Tour\r')
local replay = settled('Tell the pane where to look')
assert(contains('Changed files', replay), 'sidebar disappeared on return\n' .. replay)
key(' ')
see('Keep the question within reach')
"#,
    )
    .unwrap();
}

#[test]
fn sidebar_groups_files_and_highlights_selection() {
    let mut evidence = sample_evidence();
    for path in ["crates/ralph/src/chat/pane/extra.rs", "plain.xyz"] {
        evidence.files.push(SourceFile {
            path: path.into(),
            before: None,
            after: Some("x\n".into()),
        });
    }
    play_with_evidence(BriefNotice::Used, sample_story(), evidence, r#"
settled(notice)
vim.o.columns = 132
vim.o.lines = math.max(vim.o.lines, 41)
vim.cmd('wincmd =')
vim.cmd('resize 40')
assert(vim.fn.jobresize(job, 132, 40) == 1)
assert(vim.api.nvim_win_get_width(0) == 132 and vim.api.nvim_win_get_height(0) == 40)
local pty = vim.api.nvim_get_chan_info(job).pty
assert(vim.trim(vim.fn.system('stty size < ' .. vim.fn.shellescape(pty))) == '40 132')
settled('Changed files')
local probe = [[
local result = {lines={}, marks={}}
for _, win in ipairs(vim.api.nvim_list_wins()) do
  local buf = vim.api.nvim_win_get_buf(win)
  local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
  if table.concat(lines, '\n'):find('Changed files', 1, true) then
    result.lines = lines
    result.width = vim.api.nvim_win_get_width(win)
    result.focusable = vim.api.nvim_win_get_config(win).focusable
    result.modifiable = vim.bo[buf].modifiable
    result.readonly = vim.bo[buf].readonly
    for _, mark in ipairs(vim.api.nvim_buf_get_extmarks(buf, -1, 0, -1, {details=true})) do
      local d = mark[4]
      local group = d.hl_group or d.line_hl_group
      local hl = type(group) == 'string' and vim.api.nvim_get_hl(0, {name=group, link=false}) or {}
      table.insert(result.marks, {row=mark[2]+1, fg=hl.fg, bg=hl.bg, bold=hl.bold, line=d.line_hl_group ~= nil})
    end
  end
end
vim.fn.writefile({vim.json.encode(result)}, 'sidebar.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'sidebar.lua')
local function inspect()
  vim.fn.delete('sidebar.json')
  key(':luafile sidebar.lua\r')
  return read_json('sidebar.json', 'sidebar probe missing')
end
local result = inspect()
local text = table.concat(result.lines, '\n')
assert(text:find('Changed files · 5', 1, true), text)
local folders = {}
for row, line in ipairs(result.lines) do
  if line:find(' ', 1, true) then table.insert(folders, {row=row, text=line}) end
end
assert(#folders == 3, text)
assert(folders[1].text:find('pane/', 1, true), text)
assert(folders[2].text:find('chat_pane/', 1, true), text)
assert(folders[3].text:find('serve_connect/', 1, true), text)
assert(result.width == 26 and result.focusable == false and result.modifiable == false and result.readonly == true, 'sidebar window options')
assert(text:find('›   run.rs', 1, true), text)
assert(text:find('    extra.rs', 1, true), text)
assert(text:find('   plain.xyz', 1, true), text)
assert(text:find('run.rs', 1, true) < text:find('extra.rs', 1, true) and text:find('extra.rs', 1, true) < text:find('machine.rs', 1, true), text)
assert(text:find('plain.xyz', 1, true) > text:find('serve_connect/', 1, true), text)
local function marked(fragment, predicate)
  for row, line in ipairs(result.lines) do
    if line:find(fragment, 1, true) then
      for _, mark in ipairs(result.marks) do
        if mark.row == row and predicate(mark) then return true end
      end
    end
  end
  return false
end
assert(marked('', function(m) return m.fg == 0x7aa2f7 end), 'folder color')
assert(marked('run.rs', function(m) return m.fg == 0xDEA584 end), 'Rust icon color')
assert(marked('plain.xyz', function(m) return m.fg == 0x6d8086 end), 'default icon color')
assert(marked('run.rs', function(m) return m.line and m.bold and m.bg end), 'selected row highlight')
key(' ')
key(' ')
settled('Tell the pane where to look')
result = inspect()
assert(marked('machine.rs', function(m) return m.line and m.bold and m.bg end), 'selection did not follow card')
assert(table.concat(result.lines, '\n'):find('›   machine.rs', 1, true), 'selection marker did not follow card')
assert(not table.concat(result.lines, '\n'):find('›   run.rs', 1, true), 'stale selection marker')
assert(not marked('run.rs', function(m) return m.line and m.bold and m.bg end), 'stale selection highlight')
"#).unwrap();
}

#[test]
fn header_falls_back_to_language_and_path() {
    play_sample(BriefNotice::Used, sample_story(), r#"
local snapshot = settled(notice)
assert(contains('Rust · crates/ralph/src/chat/pane/run.rs', snapshot), 'missing language and path fallback\n' .. snapshot)
"#).unwrap();
}

#[test]
fn non_quote_syntax_is_muted_only_during_tour() {
    play_sample(BriefNotice::Used, sample_story(), r#"
local probe = [[
local marks = vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})
local muted, quote, colors = 0, 0, {}
for _, mark in ipairs(marks) do
  local group = mark[4].hl_group or ''
  if type(group) == 'string' and group:match('^TourMuted') then
    muted = muted + 1
    local fg = vim.api.nvim_get_hl(0, {name=group, link=false}).fg
    if fg then
      local r, g, b = bit.rshift(fg, 16), bit.band(bit.rshift(fg, 8), 255), bit.band(fg, 255)
      if r ~= g or g ~= b then colors[tostring(fg)] = true end
    end
    if mark[2] == 0 then quote = quote + 1 end
  end
end
vim.fn.writefile({vim.json.encode({muted=muted, quote=quote, colors=vim.tbl_count(colors)})}, 'muted.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'muted.lua')
key(':luafile muted.lua\r')
local result = read_json('muted.json', 'muted probe missing')
assert(result.muted > 0 and result.quote == 0 and result.colors >= 2, 'syntax muting missing or overlaps quote\n' .. screen())
key('\027')
vim.fn.delete('muted.json')
key(':luafile muted.lua\r')
result = read_json('muted.json', 'exploration probe missing')
assert(result.muted == 0, 'syntax remains muted in exploration\n' .. screen())
"#).unwrap();
}

fn play_context_fixture(
    language: &str,
    path: &str,
    versions: (&str, &str),
    lines: (usize, usize),
    expected: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let (before, after) = versions;
    let (first, second) = lines;
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    let mut evidence = sample_evidence();
    evidence.files[0].path = path.into();
    evidence.files[0].before = Some(before.into());
    evidence.files[0].after = Some(after.into());
    let mut story = sample_story();
    story["setup"]["path"] = json!(path);
    story["middle"][0]["path"] = json!(path);
    story["setup"]["before"] = json!({"first":first,"lines":[old[first - 1]]});
    story["setup"]["after"] = json!({"first":first,"lines":[new[first - 1]]});
    story["middle"][0]["before"] = json!({"first":second,"lines":[old[second - 1]]});
    story["middle"][0]["after"] = json!({"first":second,"lines":[new[second - 1]]});
    let setup = format!(
        r#"
local site = vim.fn.getcwd() .. '/../isolated-data/site'
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries/{language}', 'p')
local parser = vim.api.nvim_get_runtime_file('parser/{language}.*', false)[1]
assert(parser, 'bundled {language} parser missing')
assert(vim.uv.fs_copyfile(parser, site .. '/parser/{language}.so'))
vim.fn.writefile({{'(_) @keyword'}}, site .. '/queries/{language}/highlights.scm')
"#
    );
    let actions = format!(
        r#"
local snapshot = settled(notice)
assert(contains({expected:?}, snapshot), 'breadcrumb missing: ' .. {expected:?} .. '\n' .. snapshot)
assert(contains({path:?}, snapshot), 'literal path missing\n' .. snapshot)
key('\t')
snapshot = settled('Old version')
assert(contains({expected:?}, snapshot), 'breadcrumb missing on before side\n' .. snapshot)
"#
    );
    play_with_setup(BriefNotice::Used, story, evidence, &setup, &actions)
}

#[test]
fn lua_breadcrumb_uses_enclosing_function_on_both_sides() {
    play_context_fixture(
        "lua",
        "example%literal.lua",
        (
            "function greet()\n  return 'old'\nend\nseparator()\nlocal gamma = 1\n",
            "function greet()\n  return 'hi'\nend\nseparator()\nlocal gamma = 2\n",
        ),
        (2, 5),
        "Lua · example%literal.lua · function greet",
    )
    .unwrap();
}

#[test]
fn markdown_breadcrumb_uses_heading_chain() {
    play_context_fixture(
        "markdown",
        "example.md",
        (
            "# First\n\n## Second\n\nold\n\nsame\n\ngamma1\n",
            "# First\n\n## Second\n\nnew\n\nsame\n\ngamma2\n",
        ),
        (5, 9),
        "Markdown · example.md · First › Second",
    )
    .unwrap();
}

#[test]
fn markdown_header_drops_outer_heading_with_wide_basename() {
    play_context_fixture(
        "markdown",
        "資料.md",
        (
            "# A very long outer heading that takes up nearly all of the available header width\n\n## 設定方法\n\nold\n\nsame\n\ngamma1\n",
            "# A very long outer heading that takes up nearly all of the available header width\n\n## 設定方法\n\nnew\n\nsame\n\ngamma2\n",
        ),
        (5, 9),
        "Markdown · 資料.md · 設定方法",
    )
    .unwrap();
}

#[test]
fn lua_header_finds_declaration_inside_annotated_quote() {
    let before = "local prior = 0\nseparator()\nlocal gamma = 1\nfunction later()\nend\n";
    let after = "---@deprecated\n--- Details\n\nfunction greet()\n  return 2\nend\nseparator()\n--- next\nfunction later()\nend\n";
    let mut evidence = sample_evidence();
    evidence.files[0].path = "example.lua".into();
    evidence.files[0].before = Some(before.into());
    evidence.files[0].after = Some(after.into());
    let mut story = sample_story();
    story["setup"]["path"] = json!("example.lua");
    story["middle"][0]["path"] = json!("example.lua");
    story["setup"]["before"] = json!({"first":1,"lines":["local prior = 0\n"]});
    story["setup"]["after"] = json!({"first":1,"lines":["---@deprecated\n", "--- Details\n", "\n", "function greet()\n", "  return 2\n", "end\n"]});
    story["middle"][0]["before"] = json!({"first":3,"lines":["local gamma = 1\n"]});
    story["middle"][0]["after"] = json!({"first":8,"lines":["--- next\n"]});
    play_with_setup(BriefNotice::Used, story, evidence, r#"
local site = vim.fn.getcwd() .. '/../isolated-data/site'
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries/lua', 'p')
local parser = vim.api.nvim_get_runtime_file('parser/lua.*', false)[1]
assert(parser, 'bundled lua parser missing')
assert(vim.uv.fs_copyfile(parser, site .. '/parser/lua.so'))
vim.fn.writefile({'(_) @keyword'}, site .. '/queries/lua/highlights.scm')
"#, r#"
local snapshot = settled(notice)
assert(contains('Lua · example.lua · function greet', snapshot), 'declaration missing from header\n' .. snapshot)
key(' ')
snapshot = settled('One hint had two jobs')
local header = vim.trim(snapshot:match('([^\n]*)'))
assert(header == 'Lua · example.lua', 'unexpected header: ' .. header)
"#).unwrap();
}

#[test]
fn header_shortens_path_at_component_boundary() {
    let path = format!("{}/src/config/check.rs", "folder".repeat(15));
    let mut evidence = sample_evidence();
    evidence.files[0].path = path.clone();
    let mut story = sample_story();
    story["setup"]["path"] = json!(path);
    story["middle"][0]["path"] = json!(path);
    play_with_setup(
        BriefNotice::Used,
        story,
        evidence,
        "",
        r#"
local snapshot = settled(notice)
local header = vim.trim(snapshot:match('([^\n]*)'))
assert(header == 'Rust · …/src/config/check.rs', 'unexpected header: ' .. header)
"#,
    )
    .unwrap();
}

#[test]
fn paged_quote_header_tracks_visible_lua_function() {
    let before = "local prior = 0\nseparator()\nlocal gamma = 1\n";
    let mut quote = vec!["function first()\n".to_string()];
    quote.extend((1..=30).map(|n| format!("  local first_{n:02} = {n}\n")));
    quote.extend([
        "end\n".into(),
        "---@deprecated\n".into(),
        "--- Details\n".into(),
        "\n".into(),
        "function second()\n".into(),
    ]);
    quote.extend((1..=30).map(|n| format!("  local second_{n:02} = {n}\n")));
    quote.push("end\n".into());
    let after = format!("{}separator()\nlocal gamma = 2\n", quote.concat());
    let mut evidence = sample_evidence();
    evidence.files[0].path = "paged.lua".into();
    evidence.files[0].before = Some(before.into());
    evidence.files[0].after = Some(after);
    let mut story = sample_story();
    story["setup"]["path"] = json!("paged.lua");
    story["middle"][0]["path"] = json!("paged.lua");
    story["setup"]["passage"] = json!("A short story about this change.");
    story["setup"]["before"] = json!({"first":1,"lines":["local prior = 0\n"]});
    story["setup"]["after"] = json!({"first":1,"lines":quote});
    story["middle"][0]["before"] = json!({"first":3,"lines":["local gamma = 1\n"]});
    story["middle"][0]["after"] = json!({"first":quote.len()+2,"lines":["local gamma = 2\n"]});
    play_with_setup(BriefNotice::Used, story, evidence, r#"
local site = vim.fn.getcwd() .. '/../isolated-data/site'
vim.fn.mkdir(site .. '/parser', 'p')
vim.fn.mkdir(site .. '/queries/lua', 'p')
local parser = vim.api.nvim_get_runtime_file('parser/lua.*', false)[1]
assert(parser, 'bundled lua parser missing')
assert(vim.uv.fs_copyfile(parser, site .. '/parser/lua.so'))
vim.fn.writefile({'(_) @keyword'}, site .. '/queries/lua/highlights.scm')
"#, r#"
local snapshot = settled('Card page 1 of ')
assert(contains('Lua · paged.lua · function first', snapshot), 'first page header missing\n' .. snapshot)
local page, total = snapshot:match('Card page (%d+) of (%d+)')
page, total = tonumber(page), tonumber(total)
local found = false
local second_page
while page < total do
  key('\027[6~')
  page = page + 1
  snapshot = settled('Card page ' .. page .. ' of ')
  if contains('second_20', snapshot) then
    assert(contains('Lua · paged.lua · function second', snapshot), 'second page header missing\n' .. snapshot)
    found = true
    second_page = page
    break
  end
end
assert(found, 'second function page missing')
while page > 1 do
  key('\027[5~')
  page = page - 1
  snapshot = settled('Card page ' .. page .. ' of ')
end
assert(contains('Lua · paged.lua · function first', snapshot), 'first header not restored\n' .. snapshot)
for n = 2, second_page do
  key(' ')
  snapshot = settled('Card page ' .. n .. ' of ')
end
assert(contains('Lua · paged.lua · function second', snapshot), 'Space did not update header\n' .. snapshot)
for n = second_page - 1, 1, -1 do
  key('b')
  snapshot = settled('Card page ' .. n .. ' of ')
end
assert(contains('Lua · paged.lua · function first', snapshot), 'b did not restore header\n' .. snapshot)
key(' ')
snapshot = settled('Card page 2 of ')
assert(contains('Lua · paged.lua · function first', snapshot), 'page two first header missing\n' .. snapshot)
vim.o.columns = 120
vim.o.lines = 45
vim.cmd('wincmd =')
vim.cmd('resize 44')
assert(vim.fn.jobresize(job, 120, 44) == 1)
snapshot = settled('Changed files')
assert(contains('Lua · paged.lua · function second', snapshot), 'resize did not update header\n' .. snapshot)
key('\t')
snapshot = settled('Old version')
local header = vim.trim(vim.split(snapshot:match('([^\n]*)'), '│', {plain=true})[1])
assert(header == 'Lua · paged.lua', 'old side header unexpected: ' .. header)
key('\t')
snapshot = settled('New version')
assert(contains('Lua · paged.lua · function first', snapshot), 'new side header missing\n' .. snapshot)
"#).unwrap();
}

#[test]
fn sidebar_selected_icons_keep_rendered_filetype_colors() {
    let mut evidence = sample_evidence();
    evidence.files[1].path = "crates/core/src/chat_pane/machine.md".into();
    let mut story = sample_story();
    for index in 1..=3 {
        story["middle"][index]["path"] = json!("crates/core/src/chat_pane/machine.md");
    }
    play_with_setup(
        BriefNotice::Used,
        story,
        evidence,
        r#"
vim.o.termguicolors = true
"#,
        r#"
settled(notice)
vim.o.columns = 120
vim.o.lines = 45
vim.cmd('wincmd =')
vim.cmd('resize 44')
assert(vim.fn.jobresize(job, 120, 44) == 1)
settled('Changed files')
local capture = [[
local function capture()
  vim.api.nvim__inspect_cell(1, 0, 0)
  vim.cmd('redraw!')
  local result = {rows={}, windows={}}
  for row = 0, vim.o.lines - 1 do
    local cells = {}
    for col = 0, vim.o.columns - 1 do
      cells[#cells + 1] = vim.api.nvim__inspect_cell(1, row, col)
    end
    result.rows[#result.rows + 1] = cells
  end
  for _, win in ipairs(vim.api.nvim_list_wins()) do
    result.windows[#result.windows + 1] = {position=vim.api.nvim_win_get_position(win), width=vim.api.nvim_win_get_width(win), height=vim.api.nvim_win_get_height(win)}
  end
  return result
end
]]
vim.fn.writefile(vim.split(capture .. "\nvim.fn.writefile({vim.json.encode(capture())}, 'icon-screen.json')", '\n'), 'icon-screen.lua')
local function outer_capture()
  vim.cmd('redraw!')
  local result = {rows={}, windows={}}
  for row = 1, vim.o.lines do
    local cells = {}
    for col = 1, vim.o.columns do
      cells[#cells + 1] = {vim.fn.screenstring(row, col)}
    end
    result.rows[#result.rows + 1] = cells
  end
  for _, win in ipairs(vim.api.nvim_list_wins()) do
    result.windows[#result.windows + 1] = {position=vim.api.nvim_win_get_position(win), width=vim.api.nvim_win_get_width(win), height=vim.api.nvim_win_get_height(win)}
  end
  return result
end
local function inspect()
  vim.fn.delete('icon-screen.json')
  key(':luafile icon-screen.lua\r')
  return read_json('icon-screen.json', 'icon screen probe missing')
end
local outer = outer_capture()
local first = inspect()
key(' ')
key(' ')
settled('Tell the pane where to look')
local second = inspect()
local function find(result, filename, glyph)
  for row, cells in ipairs(result.rows) do
    local text = ''
    for _, cell in ipairs(cells) do text = text .. (cell[1] or ' ') end
    if text:find(filename, 1, true) then
      for col, cell in ipairs(cells) do
        if cell[1] == glyph then
          local name_col = col + 1
          while cells[name_col] and cells[name_col][1] == ' ' do name_col = name_col + 1 end
          for _, win in ipairs(result.windows) do
            local top, left = win.position[1], win.position[2]
            if row - 1 >= top and row - 1 < top + win.height and col - 1 >= left and col - 1 < left + win.width then
              return {icon=cell[2], name=cells[name_col][2], left=cells[left + 1][2], right=cells[left + win.width][2], selected=text:find('›', 1, true) ~= nil}
            end
          end
        end
      end
    end
  end
end
local rust, markdown = find(first, 'run.rs', ''), find(first, 'machine.md', '')
local rust_after, markdown_after = find(second, 'run.rs', ''), find(second, 'machine.md', '')
local function dump(label, result)
  io.stderr:write(label .. ' windows: ' .. vim.inspect(result.windows) .. '\n')
  for row, cells in ipairs(result.rows) do
    local text = ''
    for _, cell in ipairs(cells) do text = text .. (cell[1] or ' ') end
    io.stderr:write(string.format('%s %d: %s\n', label, row, text))
  end
end
local function check(condition, message)
  if not condition then
    dump('first', first)
    dump('second', second)
    dump('outer', outer)
    for label, item in pairs({rust=rust, markdown=markdown, rust_after=rust_after, markdown_after=markdown_after}) do
      io.stderr:write(string.format('%s foreground=%s background=%s details=%s\n', label, item.icon.foreground and string.format('#%06X', item.icon.foreground) or 'nil', item.icon.background and string.format('#%06X', item.icon.background) or 'nil', vim.inspect(item)))
    end
    error(message)
  end
end
check(rust and markdown and rust_after and markdown_after, 'icons missing')
check(rust.selected and not markdown.selected and not rust_after.selected and markdown_after.selected, 'selection marker')
check(rust.icon.foreground == 0xDEA584 and rust_after.icon.foreground == 0xDEA584
  and markdown.icon.foreground == 0xDDDDDD and markdown_after.icon.foreground == 0xDDDDDD, 'icon colors')
for _, selected in ipairs({rust, markdown_after}) do
  check(selected.icon.background == 0x292e42 and selected.left.background == 0x292e42
    and selected.right.background == 0x292e42 and selected.name.background == 0x292e42
    and selected.name.bold, 'selected row highlight')
end
"#,
    )
    .unwrap();
}
