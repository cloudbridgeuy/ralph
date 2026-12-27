local data = vim.fn.stdpath('data')
local private = vim.fn.getcwd()
vim.fn.stdpath = function(what)
  if what == 'config_dirs' or what == 'data_dirs' then return {} end
  return private .. '/' .. what
end
pcall(vim.keymap.del, { 'i', 's' }, '<Tab>')
pcall(vim.keymap.del, { 'i', 's' }, '<S-Tab>')
vim.o.modeline = false
vim.o.exrc = false
vim.o.swapfile = false
vim.o.undofile = false
vim.o.backup = false
vim.o.writebackup = false
vim.o.scrolloff = 0
vim.o.shadafile = 'NONE'
vim.o.loadplugins = false
vim.o.laststatus = 0
vim.o.showtabline = 0
vim.o.cmdheight = 0
vim.o.showcmd = false
vim.o.ruler = false
vim.o.showmode = false
vim.o.shortmess = vim.o.shortmess .. 'IF'
vim.o.messagesopt = 'wait:800,history:500'
vim.o.termguicolors = true
vim.o.fillchars = 'eob: '
if vim.v.servername ~= '' then pcall(vim.fn.serverstop, vim.v.servername) end
vim.cmd('syntax on')
vim.cmd('filetype off')

local bundle = _G.tour_bundle
local story, evidence = bundle.story, bundle.evidence
local cards = { story.setup }
for _, card in ipairs(story.middle) do table.insert(cards, card) end
table.insert(cards, story.conclusion.card)
local index, side, active, page = 1, 'after', true, 1
local namespace = vim.api.nvim_create_namespace('tour')
local buffers = {}
local bar_buf, bar_win
local notice = 'Quotes checked against git. The explanation was not checked.'
local briefs = {
  Missing = 'Plan missing. This tour uses the ticket and code.',
  Unsafe = 'Plan skipped because its path was unsafe.',
  UsedBeforeLoss = 'The writer used an earlier plan, now missing or unsafe.',
}
local highlights = {
  Normal = { fg = '#c0caf5', bg = '#1a1b26' },
  LineNr = { fg = '#828bb8', bg = '#1a1b26' }, SignColumn = { fg = '#828bb8', bg = '#1a1b26' },
  TourFocus = { bg = '#24283b' }, TourDim = { fg = '#828bb8' },
  TourSign = { fg = '#7aa2f7' }, TourTitle = { fg = '#7dcfff', bg = '#292e42', bold = true },
  TourCodeBold = { fg = '#9ece6a', bg = '#292e42', bold = true }, TourCode = { fg = '#9ece6a', bg = '#292e42' }, TourBold = { fg = '#c0caf5', bg = '#292e42', bold = true },
  TourHeading = { fg = '#e0af68', bg = '#292e42', bold = true },
  TourText = { fg = '#c0caf5', bg = '#292e42' }, TourRemoved = { fg = '#f7768e', bg = '#292e42' },
  TourEdge = { fg = '#7aa2f7', bg = '#292e42' }, TourRemovedEdge = { fg = '#f7768e', bg = '#292e42' },
  TourBar = { bg = '#292e42', fg = '#c0caf5' },
  Comment = { fg = '#858fba', italic = true }, Constant = { fg = '#ff9e64' },
  String = { fg = '#9ece6a' }, Character = { fg = '#9ece6a' }, Number = { fg = '#ff9e64' },
  Boolean = { fg = '#ff9e64' }, Float = { fg = '#ff9e64' }, Identifier = { fg = '#c0caf5' },
  Function = { fg = '#7aa2f7' }, Statement = { fg = '#bb9af7' }, Keyword = { fg = '#bb9af7' },
  Operator = { fg = '#89ddff' }, PreProc = { fg = '#bb9af7' }, Type = { fg = '#2ac3de' },
  Special = { fg = '#7dcfff' }, Delimiter = { fg = '#a9b1d6' },
  ['@variable'] = { fg = '#c0caf5' }, ['@variable.parameter'] = { fg = '#e0af68' },
  ['@property'] = { fg = '#73daca' }, ['@variable.member'] = { fg = '#73daca' }, ['@function'] = { fg = '#7aa2f7' },
  ['@keyword'] = { fg = '#bb9af7' }, ['@type'] = { fg = '#2ac3de' },
  ['@string'] = { fg = '#9ece6a' }, ['@comment'] = { fg = '#858fba', italic = true },
  ['@number'] = { fg = '#ff9e64' }, ['@constant'] = { fg = '#ff9e64' },
  ['@operator'] = { fg = '#89ddff' }, ['@punctuation'] = { fg = '#a9b1d6' },
}
for group, style in pairs(highlights) do vim.api.nvim_set_hl(0, group, style) end

local function present(value)
  return value ~= nil and value ~= vim.NIL
end

local function scratch(lines, listed)
  local buf = vim.api.nvim_create_buf(listed or false, true)
  vim.bo[buf].buftype = 'nofile'
  vim.bo[buf].bufhidden = 'hide'
  vim.bo[buf].swapfile = false
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  vim.bo[buf].modifiable = false
  vim.bo[buf].readonly = true
  return buf
end

local parser_cache = {}
local uv = vim.uv
local data_root = uv.fs_realpath(data)
local cwd_root = uv.fs_realpath(private)

local function site_file(parts)
  if not data_root then return nil end
  local path = data_root .. '/' .. table.concat(parts, '/')
  local real = uv.fs_realpath(path)
  if not real or not vim.startswith(real, data_root .. '/') then return nil end
  if cwd_root and (real == cwd_root or real:sub(1, #cwd_root + 1) == cwd_root .. '/') then return nil end
  local stat = uv.fs_stat(real)
  if not stat or stat.type ~= 'file' then return nil end
  return real
end

local function query_source(lang, seen)
  if not lang:match('^[%w_]+$') or seen[lang] then return nil end
  seen[lang] = true
  local path = site_file({ 'site', 'queries', lang, 'highlights.scm' })
  if not path then return nil end
  local file = io.open(path, 'r')
  if not file then return nil end
  local source = file:read('*a')
  file:close()
  local inherited = {}
  for line in (source .. '\n'):gmatch('(.-)\n') do
    local parents = line:match('^%s*;%s*inherits:%s*(.-)%s*$')
    if parents then
      for parent in parents:gmatch('[^,%s]+') do
        local optional = parent:match('^%(([%w_]+)%)$')
        if seen[optional or parent] then return nil end
        local parent_source = query_source(optional or parent, seen)
        if not parent_source and not optional then return nil end
        if parent_source then table.insert(inherited, parent_source) end
      end
    end
  end
  seen[lang] = nil
  table.insert(inherited, source)
  return table.concat(inherited, '\n')
end

local function start_parser(buf, filetype)
  local lang = filetype and vim.treesitter.language.get_lang(filetype)
  if not lang or not lang:match('^[%w_]+$') then return false end
  if parser_cache[lang] == nil then
    local ok, result = pcall(function()
      local path = site_file({ 'site', 'parser', lang .. '.so' })
      local source = path and query_source(lang, {})
      if not source or not vim.treesitter.language.add(lang, { path = path }) then return false end
      vim.treesitter.query.set(lang, 'highlights', '\n' .. source)
      vim.treesitter.query.set(lang, 'injections', '')
      local query = vim.treesitter.query.get(lang, 'highlights')
      return query and #query.captures > 0 and query or false
    end)
    parser_cache[lang] = ok and result or false
  end
  if not parser_cache[lang] then return false end
  local ok = pcall(function()
    local parser = vim.treesitter.get_parser(buf, lang)
    for _, tree in ipairs(parser:parse()) do
      for _ in parser_cache[lang]:iter_captures(tree:root(), buf) do end
    end
    vim.treesitter.start(buf, lang)
  end)
  if not ok then pcall(vim.treesitter.stop, buf) end
  return ok
end

for _, file in ipairs(evidence.files) do
  buffers[file.path] = {}
  for _, name in ipairs({ 'before', 'after' }) do
    if present(file[name]) then
      local lines = vim.split(file[name], '\n', { plain = true })
      if lines[#lines] == '' then table.remove(lines) end
      local buf = scratch(lines, true)
      vim.api.nvim_buf_set_name(buf, 'tour://' .. name .. '/' .. file.path)
      local syntax = vim.filetype.match({ filename = file.path })
      if not start_parser(buf, syntax) and syntax and #vim.api.nvim_get_runtime_file('syntax/' .. syntax .. '.vim', false) > 0 then
        vim.bo[buf].syntax = syntax
      end
      buffers[file.path][name] = buf
    end
  end
end

local function split_cells(text, width)
  local result, line = {}, ''
  for token in text:gmatch('%s*%S+%s*') do
    if line ~= '' and vim.fn.strdisplaywidth(line .. token) > width then
      table.insert(result, line)
      line = ''
    end
    for i = 0, vim.fn.strchars(token) - 1 do
      local char = vim.fn.strcharpart(token, i, 1)
      if line ~= '' and vim.fn.strdisplaywidth(line .. char) > width then
        table.insert(result, line)
        line = ''
      end
      line = line .. char
    end
  end
  if line ~= '' then table.insert(result, line) end
  return result
end

local function wrap(text, width)
  local result, line = {}, ''
  for word in text:gmatch('%S+') do
    local candidate = line == '' and word or line .. ' ' .. word
    if line ~= '' and vim.fn.strdisplaywidth(candidate) > width then
      table.insert(result, line)
      line = ''
    end
    if vim.fn.strdisplaywidth(word) > width then
      local pieces = split_cells(word, width)
      for i = 1, #pieces - 1 do table.insert(result, pieces[i]) end
      line = pieces[#pieces] or ''
    else
      line = line == '' and word or line .. ' ' .. word
    end
  end
  if line ~= '' then table.insert(result, line) end
  return result
end

local function normalize_prose(source, literal)
  local normalized, mapped, pending, bold, bold_start, i = '', {}, nil, false, nil, 1
  local function append(part, group)
    for byte = 1, #part do
      local char = part:sub(byte, byte)
      if char == ' ' then
        if #normalized > 0 and not pending then pending = group end
      else
        if pending then normalized = normalized .. ' '; mapped[#normalized] = pending; pending = nil end
        normalized = normalized .. char
        mapped[#normalized] = group
      end
    end
  end
  while i <= #source do
    local char = source:sub(i, i)
    if not literal and char == '`' then
      local close = source:find('`', i + 1, true)
      if not close or close == i + 1 or source:sub(i + 1, close - 1):match('^%s*$') then
        return normalize_prose(source, true)
      end
      append(source:sub(i + 1, close - 1), bold and 'TourCodeBold' or 'TourCode')
      i = close + 1
    elseif not literal and source:sub(i, i + 1) == '**' then
      if source:sub(i - 1, i - 1) == '*' or source:sub(i + 2, i + 2) == '*' then
        return normalize_prose(source, true)
      end
      if bold then
        if #normalized == bold_start or source:sub(i - 1, i - 1):match('%s') then return normalize_prose(source, true) end
        bold = false
      else
        if source:sub(i + 2, i + 2):match('%s') then return normalize_prose(source, true) end
        bold, bold_start = true, #normalized
      end
      i = i + 2
    else
      append(char, bold and 'TourBold' or 'TourText')
      i = i + 1
    end
  end
  if bold then return normalize_prose(source, true) end
  return normalized, mapped
end

local function prose(text, width)
  local result, fenced = {}, false
  for _, source in ipairs(vim.split(text, '\n', { plain = true })) do
    local fence = source:match('^%s*```') ~= nil
    local literal = fenced or fence or source:match('^%s*#') or source:match('^%s*|') or source:match('^%s+%- ')
    if fence and not source:match('^%s*```.-```') then fenced = not fenced end
    local list = not literal and source:sub(1, 2) == '- '
    local body = list and source:sub(3) or source
    local indent = literal and body:match('^%s*') or ''
    local normalized, mapped = normalize_prose(body:sub(#indent + 1), literal)
    local parts = wrap(normalized, list and math.max(1, width - 2) or math.max(1, width - #indent))
    if #parts == 0 then parts = { '' }; indent = '' end
    local offset = 1
    for n, part in ipairs(parts) do
      local chunks = {}
      if list then table.insert(chunks, { n == 1 and '- ' or '  ', 'TourText' })
      elseif n == 1 and indent ~= '' then table.insert(chunks, { indent, 'TourText' }) end
      while normalized:sub(offset, offset) == ' ' do offset = offset + 1 end
      local start, finish = offset, offset + #part - 1
      while start <= finish do
        local group, stop = mapped[start], start
        while stop < finish and mapped[stop + 1] == group do stop = stop + 1 end
        table.insert(chunks, { normalized:sub(start, stop), group })
        start = stop + 1
      end
      if #chunks == 0 then table.insert(chunks, { '', 'TourText' }) end
      if source:match('^%s*$') then chunks.blank = true end
      table.insert(result, chunks)
      offset = finish + 1
    end
  end
  return result
end

local function close_bar()
  if bar_win and vim.api.nvim_win_is_valid(bar_win) then vim.api.nvim_win_close(bar_win, true) end
  bar_win = nil
end

local function show_bar(lines)
  close_bar()
  bar_buf = bar_buf or scratch({})
  vim.bo[bar_buf].readonly = false
  vim.bo[bar_buf].modifiable = true
  vim.api.nvim_buf_set_lines(bar_buf, 0, -1, false, lines)
  vim.bo[bar_buf].modifiable = false
  vim.bo[bar_buf].readonly = true
  bar_win = vim.api.nvim_open_win(bar_buf, false, {
    relative = 'editor', row = vim.o.lines - vim.o.cmdheight - #lines, col = 0,
    width = vim.o.columns, height = #lines, style = 'minimal', focusable = false, zindex = 50,
  })
  vim.wo[bar_win].winhighlight = 'Normal:TourBar'
end

local function clear_marks()
  for _, sides in pairs(buffers) do
    for _, buf in pairs(sides) do vim.api.nvim_buf_clear_namespace(buf, namespace, 0, -1) end
  end
end

local function render()
  if not active then return end
  local card = cards[index]
  if not present(card[side]) then side = side == 'after' and 'before' or 'after' end
  local span, buf = card[side], buffers[card.path][side]
  clear_marks()
  vim.api.nvim_win_set_buf(0, buf)
  vim.wo.number = true
  vim.wo.wrap = false
  local bar = {}
  for _, line in ipairs(wrap(notice, vim.o.columns)) do table.insert(bar, line) end
  if index == 1 and briefs[evidence.brief] then
    for _, line in ipairs(wrap(briefs[evidence.brief], vim.o.columns)) do table.insert(bar, line) end
  end
  local location = (side == 'after' and 'After ' or 'Before ') .. evidence[side]:sub(1, 8)
    .. ' · ' .. card.path .. ':' .. span.first .. '-' .. (span.first + #span.lines - 1)
  for _, line in ipairs(wrap(location, vim.o.columns)) do table.insert(bar, line) end
  for _, line in ipairs(wrap('Space next  b back  Tab side  PgUp/Dn scroll  r replay  Esc explore  q quit', vim.o.columns)) do table.insert(bar, line) end
  local width = math.max(1, math.min(90, vim.o.columns - 4))
  local title = wrap(index .. '/' .. #cards .. ' · ' .. card.title, width)
  local content = {}
  local function add(text, group)
    for _, line in ipairs(wrap(text, width)) do table.insert(content, { { line, group or 'TourText' } }) end
  end
  local function add_prose(text)
    local lines = prose(text, width)
    while #lines > 0 and lines[1].blank do table.remove(lines, 1) end
    while #lines > 0 and lines[#lines].blank do table.remove(lines) end
    for _, line in ipairs(lines) do table.insert(content, line) end
  end
  if index == 1 then
    for _, item in ipairs(bundle.notices or {}) do add(item) end
  end
  add_prose(card.passage)
  if index == #cards then
    local ending = story.conclusion
    local function heading(text)
      table.insert(content, { { '', 'TourText' }, section = true })
      table.insert(content, { { text, 'TourHeading' } })
    end
    heading('Now')
    add_prose(ending.now)
    heading('Tests')
    if type(ending.tests) == 'table' then
      for _, id in ipairs(ending.tests) do
        for _, log in ipairs(evidence.logs) do
          if log.id == id then add(log.outcome .. '  ' .. log.name) end
        end
      end
    else
      add('Tests unknown')
    end
    heading('Not proven')
    add_prose(ending.gap)
    heading('Risk')
    add_prose(ending.risk)
  end
  if side == 'after' and present(card.before) then
    add('Removed', 'TourRemoved')
    for _, line in ipairs(card.before.lines) do
      for _, part in ipairs(split_cells('- ' .. line:gsub('[\r\n]+$', ''), width)) do
        table.insert(content, { { part, 'TourRemoved' } })
      end
    end
  end
  local screen = math.max(1, vim.o.lines - vim.o.cmdheight)
  while #title > math.max(1, screen - 3) do table.insert(content, 1, { { table.remove(title), 'TourTitle' } }) end
  local bar_limit = math.max(1, screen - #title - 2)
  while #bar > bar_limit do table.remove(bar) end
  local initial_available = screen - #bar
  local initial_gap = initial_available > #title + 2 and 1 or 0
  local paging = #title + #content + initial_gap + #span.lines > initial_available
  if paging then
    local digits = #tostring(#content + #span.lines)
    local reserve = '  page ' .. string.rep('9', digits) .. '/' .. string.rep('9', digits)
    if vim.fn.strdisplaywidth(bar[#bar] .. reserve) > vim.o.columns and #bar < bar_limit then
      table.insert(bar, '')
    end
  end
  local available = math.max(1, screen - #bar)
  local gap = available > #title + 2 and 1 or 0
  local capacity = math.max(1, math.ceil(available / 2) - #title, available - #title - gap - #span.lines)
  local ranges, first = {}, 1
  while first <= #content do
    while first <= #content and (content[first].section or content[first].blank) do first = first + 1 end
    if first > #content then break end
    local last = math.min(#content, first + capacity - 1)
    local extra = content[last].section and 2 or (content[last][1][2] == 'TourHeading' and 1 or 0)
    if extra > 0 and last + extra <= #content then
      if last + extra - first + 1 <= available - #title - gap - 1 then
        last = last + extra
      else
        local boundary = content[last].section and last or last - 1
        if boundary > first then
          last = boundary - 1
        else
          last = math.min(#content, first + math.max(1, available - #title - gap - 1) - 1)
        end
      end
    end
    table.insert(ranges, { first, last })
    first = last + 1
  end
  if #ranges == 0 then table.insert(ranges, { 1, 0 }) end
  local text_pages = #ranges
  local last_text = ranges[text_pages][2] - ranges[text_pages][1] + 1
  local shown = math.max(0, available - #title - gap - last_text)
  local code_capacity = math.max(1, available - #title - gap)
  local pages = text_pages + math.ceil(math.max(0, #span.lines - shown) / code_capacity)
  page = math.max(1, math.min(page, pages))
  if pages > 1 then
    local indicator = 'page ' .. page .. '/' .. pages
    if vim.fn.strdisplaywidth(bar[#bar] .. '  ' .. indicator) <= vim.o.columns then
      bar[#bar] = bar[#bar] == '' and indicator or bar[#bar] .. '  ' .. indicator
    else
      bar[#bar] = indicator
    end
  end
  show_bar(bar)
  local virtual = {}
  for _, line in ipairs(title) do table.insert(virtual, { { line, 'TourTitle' } }) end
  local offset = 0
  if page <= text_pages then
    for i = ranges[page][1], ranges[page][2] do table.insert(virtual, content[i]) end
  else
    offset = shown + (page - text_pages - 1) * code_capacity
  end
  for i, chunks in ipairs(virtual) do
    local group = chunks[1][2]
    local edge = group == 'TourRemoved' and 'TourRemovedEdge' or 'TourEdge'
    local line, text = { { '│ ', edge } }, ''
    for _, chunk in ipairs(chunks) do table.insert(line, chunk); text = text .. chunk[1] end
    table.insert(line, { string.rep(' ', math.max(0, width - vim.fn.strdisplaywidth(text))), group })
    virtual[i] = line
  end
  if gap > 0 then table.insert(virtual, { { ' ', 'Normal' } }) end
  local row = math.min(span.first + offset, span.first + #span.lines - 1)
  vim.api.nvim_buf_set_extmark(buf, namespace, row - 1, 0, { virt_lines = virtual, virt_lines_above = true, virt_lines_leftcol = true })
  for line = span.first - 1, span.first + #span.lines - 2 do
    vim.api.nvim_buf_set_extmark(buf, namespace, line, 0, { line_hl_group = 'TourFocus', sign_text = '▏', sign_hl_group = 'TourSign' })
  end
  local count = vim.api.nvim_buf_line_count(buf)
  if span.first > 1 then vim.api.nvim_buf_set_extmark(buf, namespace, 0, 0, { end_row = span.first - 1, hl_group = 'TourDim', hl_eol = true, priority = 200 }) end
  if span.first + #span.lines - 1 < count then vim.api.nvim_buf_set_extmark(buf, namespace, span.first + #span.lines - 1, 0, { end_row = count, hl_group = 'TourDim', hl_eol = true, priority = 200 }) end
  vim.api.nvim_win_set_cursor(0, { row, 0 })
  local spare = math.max(0, available - #virtual - (#span.lines - offset))
  local topline = page > text_pages and row or math.max(1, row - math.floor(spare / 2))
  vim.fn.winrestview({ lnum = row, topline = topline, topfill = topline == row and #virtual or 0 })
end

local function set_maps()
  for _, sides in pairs(buffers) do
    for _, buf in pairs(sides) do
      for _, key in ipairs({ '<Space>', 'b', 'r', '<Tab>', '<PageDown>', '<PageUp>', '<Esc>', 'q' }) do
        pcall(vim.keymap.del, 'n', key, { buffer = buf })
      end
      local function map(key, fn) vim.keymap.set('n', key, fn, { buffer = buf, silent = true }) end
      map('q', function() vim.cmd('qa!') end)
      map('<Esc>', function()
        active = not active
        if active then
          set_maps()
          render()
        else
          clear_marks()
          show_bar({ 'Esc return  q finish' })
          set_maps()
        end
      end)
      if active then
        map('<Space>', function() index = math.min(index + 1, #cards); side = 'after'; page = 1; render() end)
        map('b', function() index = math.max(index - 1, 1); side = 'after'; page = 1; render() end)
        map('r', function() index = 1; side = 'after'; page = 1; render() end)
        map('<Tab>', function()
          if present(cards[index].before) and present(cards[index].after) then
            side = side == 'after' and 'before' or 'after'; page = 1; render()
          end
        end)
        map('<PageDown>', function() page = page + 1; render() end)
        map('<PageUp>', function() page = page - 1; render() end)
      end
    end
  end
end

vim.api.nvim_create_user_command('Tour', function() active = true; set_maps(); render() end, {})
vim.api.nvim_create_autocmd('VimEnter', { once = true, callback = function() vim.bo.buflisted = false; set_maps(); render() end })
vim.api.nvim_create_autocmd('VimResized', { callback = function() if active then render() else show_bar({ 'Esc return  q finish' }) end end })
