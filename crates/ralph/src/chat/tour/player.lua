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
vim.api.nvim_set_hl(0, 'TourFocus', { bg = '#364d68' })
vim.api.nvim_set_hl(0, 'TourTitle', { fg = '#8bc7ff', bold = true })
vim.api.nvim_set_hl(0, 'TourText', { fg = '#d9e3ed' })
vim.api.nvim_set_hl(0, 'TourRemoved', { fg = '#f08f98' })
vim.api.nvim_set_hl(0, 'TourBar', { bg = '#29364a', fg = '#e6edf3' })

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

for _, file in ipairs(evidence.files) do
  buffers[file.path] = {}
  for _, name in ipairs({ 'before', 'after' }) do
    if present(file[name]) then
      local lines = vim.split(file[name], '\n', { plain = true })
      if lines[#lines] == '' then table.remove(lines) end
      local buf = scratch(lines, true)
      vim.api.nvim_buf_set_name(buf, 'tour://' .. name .. '/' .. file.path)
      local syntax = vim.filetype.match({ filename = file.path })
      if syntax and #vim.api.nvim_get_runtime_file('syntax/' .. syntax .. '.vim', false) > 0 then
        vim.bo[buf].syntax = syntax
      end
      buffers[file.path][name] = buf
    end
  end
end

local function split_cells(text, width)
  local result, line = {}, ''
  for i = 0, vim.fn.strchars(text) - 1 do
    local char = vim.fn.strcharpart(text, i, 1)
    if line ~= '' and vim.fn.strdisplaywidth(line .. char) > width then
      table.insert(result, line)
      line = char
    else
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
  local width = math.max(1, vim.api.nvim_win_get_width(0) - vim.fn.getwininfo(vim.api.nvim_get_current_win())[1].textoff)
  local title = wrap(index .. '/' .. #cards .. ' · ' .. card.title, width)
  local content = {}
  local function add(text, group)
    for _, line in ipairs(wrap(text, width)) do table.insert(content, { { line, group or 'TourText' } }) end
  end
  if index == 1 then
    for _, item in ipairs(bundle.notices or {}) do add(item) end
  end
  add(card.passage)
  if index == #cards then
    local ending = story.conclusion
    add(ending.now)
    if type(ending.tests) == 'table' then
      for _, id in ipairs(ending.tests) do
        for _, log in ipairs(evidence.logs) do
          if log.id == id then add(log.outcome .. '  ' .. log.name) end
        end
      end
    else
      add('Tests unknown')
    end
    add(ending.gap)
    add(ending.risk)
  end
  if side == 'after' and present(card.before) then
    for _, line in ipairs(card.before.lines) do
      for _, part in ipairs(split_cells('- ' .. line:gsub('[\r\n]+$', ''), width)) do
        table.insert(content, { { part, 'TourRemoved' } })
      end
    end
  end
  local screen = math.max(1, vim.o.lines - vim.o.cmdheight)
  while #title > math.max(1, screen - 3) do table.remove(title) end
  local bar_limit = math.max(1, screen - #title - 2)
  while #bar > bar_limit do table.remove(bar) end
  local paging = #title + #content + #span.lines > screen - #bar
  if paging then
    local digits = #tostring(#content + #span.lines)
    local reserve = '  page ' .. string.rep('9', digits) .. '/' .. string.rep('9', digits)
    if vim.fn.strdisplaywidth(bar[#bar] .. reserve) > vim.o.columns and #bar < bar_limit then
      table.insert(bar, '')
    end
  end
  local available = math.max(1, screen - #bar)
  local capacity = math.max(1, math.ceil(available / 2) - #title, available - #title - #span.lines)
  local text_pages = math.max(1, math.ceil(#content / capacity))
  local last_text = math.min(capacity, math.max(0, #content - (text_pages - 1) * capacity))
  local shown = math.max(0, available - #title - last_text)
  local code_capacity = math.max(1, available - #title)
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
    for i = (page - 1) * capacity + 1, math.min(page * capacity, #content) do table.insert(virtual, content[i]) end
  else
    offset = shown + (page - text_pages - 1) * code_capacity
  end
  local row = math.min(span.first + offset, span.first + #span.lines - 1)
  vim.api.nvim_buf_set_extmark(buf, namespace, row - 1, 0, { virt_lines = virtual, virt_lines_above = true })
  for line = span.first - 1, span.first + #span.lines - 2 do
    vim.api.nvim_buf_set_extmark(buf, namespace, line, 0, { line_hl_group = 'TourFocus' })
  end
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
