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
local index, side, active, page, total_pages = 1, 'after', true, 1, 1
local namespace = vim.api.nvim_create_namespace('tour')
local buffers = {}
local bar_buf, bar_win
local notice = 'Code matches git. The story is AI-written and may be wrong.'
local briefs = {
  Missing = 'No plan file was found, so the story uses the ticket and code.',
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

local files_buf, files_win

local function tail_cells(text, width)
  while text ~= '' and vim.fn.strdisplaywidth(text) > width do
    text = vim.fn.strcharpart(text, 1)
  end
  return text
end

local function short_path(path, width)
  if vim.fn.strdisplaywidth(path) <= width then return path end
  local suffix = path:match('[^/]+$') or path
  if vim.fn.strdisplaywidth(suffix) + 2 > width then return '…' .. tail_cells(suffix, width - 1) end
  local rest = path:sub(1, #path - #suffix):gsub('/$', '')
  while rest ~= '' do
    local component = rest:match('[^/]+$') or rest
    local candidate = component .. '/' .. suffix
    if vim.fn.strdisplaywidth(candidate) + 2 > width then break end
    suffix = candidate
    rest = rest:sub(1, #rest - #component):gsub('/$', '')
  end
  return '…/' .. suffix
end

local files_namespace = vim.api.nvim_create_namespace('tour_files')
local icons = {
  rs = { '', '#DEA584' }, md = { '', '#DDDDDD' }, toml = { '', '#9C4221' },
  lua = { '', '#51A0CF' }, json = { '', '#CBCB41' }, yaml = { '', '#D70000' },
  yml = { '', '#D70000' }, sh = { '', '#4D5A5E' }, py = { '', '#FFBC03' },
  js = { '', '#CBCB41' }, ts = { '', '#519ABA' }, html = { '', '#E44D26' },
  css = { '', '#663399' }, lock = { '', '#BBBBBB' }, default = { '', '#6D8086' },
}
for name, icon in pairs(icons) do vim.api.nvim_set_hl(0, 'TourFileIcon' .. name, { fg = icon[2] }) end
vim.api.nvim_set_hl(0, 'TourFolder', { fg = '#7aa2f7' })
vim.api.nvim_set_hl(0, 'TourCurrentFile', { bg = '#292e42', bold = true })
vim.api.nvim_set_hl(0, 'WinSeparator', { fg = '#565f89', bg = '#1a1b26' })

local function group_files()
  local groups, order = {}, {}
  for _, file in ipairs(evidence.files) do
    local clean = file.path:gsub('[%c]', ' ')
    local folder, name = clean:match('^(.*)/([^/]+)$')
    folder, name = folder or '', name or clean
    if not groups[folder] then
      groups[folder] = {}
      order[#order + 1] = folder
    end
    table.insert(groups[folder], { path = file.path, name = name })
  end
  local labels, used, counts = {}, {}, {}
  for _, folder in ipairs(order) do
    if folder ~= '' then
      local label = short_path(folder, 21) .. '/'
      counts[label] = (counts[label] or 0) + 1
      used[label] = true
    end
  end
  local n = 1
  for _, folder in ipairs(order) do
    if folder ~= '' then
      local label = short_path(folder, 21) .. '/'
      if counts[label] > 1 then
        local first = folder:match('^[^/]+')
        local budget = 20 - vim.fn.strdisplaywidth(first)
        local candidate = budget >= 3 and first .. '/' .. short_path(folder:sub(#first + 2), budget) .. '/' or nil
        if candidate and not used[candidate] then
          label = candidate
        else
          repeat
            local prefix = '[' .. n .. '] '
            local width = math.max(1, 21 - vim.fn.strdisplaywidth(prefix))
            label = prefix .. short_path(folder, width) .. '/'
            n = n + 1
          until not used[label]
        end
        used[label] = true
      end
      labels[folder] = label
    end
  end
  return groups, order, labels
end

local groups, order, labels = group_files()

local function layout_files(path)
  local code_win = vim.api.nvim_get_current_win()
  local visible = files_win and vim.api.nvim_win_is_valid(files_win)
  local total = vim.api.nvim_win_get_width(code_win) + (visible and vim.api.nvim_win_get_width(files_win) + 1 or 0)
  if total < 113 then
    if visible then vim.api.nvim_win_close(files_win, true) end
    files_win = nil
    return vim.api.nvim_win_get_width(code_win)
  end
  if not files_buf or not vim.api.nvim_buf_is_valid(files_buf) then files_buf = scratch({}) end
  if not visible then
    files_win = vim.api.nvim_open_win(files_buf, false, { split = 'right', win = code_win, width = 26, focusable = false, mouse = false })
    vim.wo[files_win].number = false
    vim.wo[files_win].relativenumber = false
    vim.wo[files_win].signcolumn = 'no'
    vim.wo[files_win].winfixwidth = true
    vim.wo[files_win].wrap = false
    vim.wo[files_win].winbar = ''
  end
  vim.opt.fillchars:append({ vert = '│' })
  local lines, marks, current = { 'Changed files · ' .. #evidence.files, '' }, {}, 1
  for i, folder in ipairs(order) do
    if folder == '' and i > 1 then lines[#lines + 1] = '' end
    if folder ~= '' then
      lines[#lines + 1] = ' ' .. labels[folder]
      marks[#marks + 1] = { #lines - 1, 0, #lines[#lines], 'TourFolder' }
    end
    for _, file in ipairs(groups[folder]) do
      local selected = file.path == path
      local ext = file.name:match('%.([^%.]+)$') or 'default'
      if not icons[ext] or (ext == 'lock' and file.name ~= 'Cargo.lock') then ext = 'default' end
      local prefix = selected and (folder == '' and '› ' or '›  ') or (folder == '' and '  ' or '   ')
      local icon = icons[ext][1]
      lines[#lines + 1] = prefix .. icon .. ' ' .. short_path(file.name, 26 - vim.fn.strdisplaywidth(prefix .. icon .. ' '))
      marks[#marks + 1] = { #lines - 1, #prefix, #prefix + #icon, 'TourFileIcon' .. ext }
      if selected then current = #lines end
    end
  end
  vim.bo[files_buf].readonly = false
  vim.bo[files_buf].modifiable = true
  vim.api.nvim_buf_set_lines(files_buf, 0, -1, false, lines)
  vim.api.nvim_buf_clear_namespace(files_buf, files_namespace, 0, -1)
  for _, mark in ipairs(marks) do
    vim.api.nvim_buf_set_extmark(files_buf, files_namespace, mark[1], mark[2], { end_col = mark[3], hl_group = mark[4] })
  end
  if current > 1 then vim.api.nvim_buf_set_extmark(files_buf, files_namespace, current - 1, 0, { line_hl_group = 'TourCurrentFile' }) end
  vim.bo[files_buf].modifiable = false
  vim.bo[files_buf].readonly = true
  vim.api.nvim_win_set_cursor(files_win, { current, 0 })
  vim.api.nvim_win_call(files_win, function()
    local view = vim.fn.winsaveview()
    local height = vim.api.nvim_win_get_height(files_win)
    view.topline = current > height - 5 and math.max(1, current - math.floor(height / 2)) or 1
    vim.fn.winrestview(view)
  end)
  return vim.api.nvim_win_get_width(code_win)
end

local declarations_by_language = {
  rust = { function_item = 'fn ', struct_item = 'struct ', enum_item = 'enum ', trait_item = 'trait ' },
  lua = { function_declaration = 'function ' },
  python = { function_definition = 'def ', class_definition = 'class ' },
  javascript = { function_declaration = 'function ', class_declaration = 'class ', method_definition = '' },
  typescript = { function_declaration = 'function ', class_declaration = 'class ', method_definition = '', interface_declaration = 'interface ' },
  go = { function_declaration = 'func ', method_declaration = 'func ', type_spec = 'type ' },
}

local function symbol_at(buf, first, last, language)
  local highlighter = vim.treesitter.highlighter.active[buf]
  if not highlighter then return nil end
  local declarations = declarations_by_language[language] or {}
  local ok, result = pcall(function()
    local tree = highlighter.tree:parse()[1]
    local function at(row)
      local line = vim.api.nvim_buf_get_lines(buf, row, row + 1, false)[1] or ''
      local col = (line:find('%S') or 1) - 1
      return tree:root():named_descendant_for_range(row, col, row, col), line
    end
    local node = at(first - 1)
    if language ~= 'markdown' then
      for row = first - 1, last - 1 do
        local candidate, line = at(row)
        local item = candidate
        local skipped = line:match('^%s*$') ~= nil
        while item do
          local kind = item:type()
          if kind == 'attribute_item' or kind == 'inner_attribute_item' or kind == 'decorator'
            or kind:find('comment', 1, true) then skipped = true end
          item = item:parent()
        end
        if not skipped then
          item = candidate
          while item do
            local kind = item:type()
            local start = item:start()
            if start == row and (declarations[kind] or (language == 'rust' and kind == 'impl_item')) then
              node = item
              break
            end
            item = item:parent()
          end
          break
        end
      end
    end
    local parts = {}
    while node do
      local kind = node:type()
      local text
      if language == 'markdown' and kind == 'section' then
        for child in node:iter_children() do
          if child:type() == 'atx_heading' or child:type() == 'setext_heading' then
            for part in child:iter_children() do
              if part:type() == 'inline' then text = vim.treesitter.get_node_text(part, buf); break end
            end
            break
          end
        end
      elseif language == 'rust' and kind == 'impl_item' then
        local field = node:field('type')[1]
        if field then text = 'impl ' .. vim.treesitter.get_node_text(field, buf) end
      else
        local prefix = declarations[kind]
        if prefix then
          local field = node:field('name')[1]
          if field then text = prefix .. vim.treesitter.get_node_text(field, buf) end
        end
      end
      if text and text ~= '' then table.insert(parts, 1, text) end
      node = node:parent()
    end
    return parts
  end)
  return ok and result or nil
end

local function show_header(buf, path, first, last, width)
  local language = vim.filetype.match({ filename = path }) or ''
  local labels = { rust = 'Rust', lua = 'Lua', markdown = 'Markdown' }
  local label = labels[language] or (language ~= '' and language:sub(1, 1):upper() .. language:sub(2) or 'Text')
  local parts = symbol_at(buf, first, last, language) or {}
  path = path:gsub('[%c]', ' ')
  for i, part in ipairs(parts) do parts[i] = part:gsub('[%c]', ' ') end
  local basename = path:match('[^/]+$') or path
  local prefix = label .. ' · '
  local measure = vim.fn.strdisplaywidth
  local base_width = measure(basename)
  if measure(prefix) + base_width > width
    or (#parts > 0 and measure(prefix) + base_width + measure(' · ') + 1 > width
      and base_width + measure(' · ') + 1 <= width) then prefix = '' end
  local available = math.max(0, width - measure(prefix) - base_width)
  local function suffix() return #parts > 0 and ' · ' .. table.concat(parts, ' › ') or '' end
  while #parts > 1 and measure(suffix()) > available do table.remove(parts, 1) end
  if #parts == 1 and measure(suffix()) > available then
    local room = available - measure(' · ')
    if room > 1 then
      parts[1] = '…' .. tail_cells(parts[1], room - 1)
    elseif room == 1 then
      parts[1] = tail_cells(parts[1], 1)
    else
      parts = {}
    end
  end
  local ending = suffix()
  local budget = math.max(0, width - measure(prefix .. ending))
  if measure(path) > budget then
    if budget >= base_width + 2 then path = short_path(path, budget)
    elseif base_width <= budget then path = basename
    else path = tail_cells(basename, budget) end
  end
  vim.wo.winbar = (prefix .. path .. ending):gsub('%%', '%%%%')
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

local function warning(columns)
  return _G.tour_unsaved and wrap('Read-only · Quitting may lose the only copy', columns) or {}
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

local function explore_bar()
  local lines = warning(vim.o.columns)
  table.insert(lines, 'Esc return  q finish')
  show_bar(lines)
end

local syntax_spans = {}

local function prepare_quote(buf, span, columns)
  local count = vim.api.nvim_buf_line_count(buf)
  local first, last = span.first - 1, span.first + #span.lines - 1
  local width = math.max(1, columns - 2 - math.max(vim.wo.numberwidth, #tostring(count) + 1))
  local tree = vim.treesitter.highlighter.active[buf] ~= nil
  local groups, captures, tokens = {}, {}, {}
  if tree then
    local parser = vim.treesitter.get_parser(buf)
    local query = parser_cache[parser:lang()]
    if query then
      for _, parsed in ipairs(parser:parse()) do
        for id, node in query:iter_captures(parsed:root(), buf, 0, count) do
          local sr, sc, er, ec = node:range()
          local group = '@' .. query.captures[id]
          tokens[#tokens + 1] = { sr, sc, er, ec, group }
          for row = math.max(sr, first), math.min(er, last - 1) do
            local from, to = row == sr and sc or 0, row == er and ec or math.huge
            if from < to then
              captures[row] = captures[row] or {}
              table.insert(captures[row], { from, to, group })
            end
          end
        end
      end
    end
  end
  local function source_group(row, col)
    if tree then
      local group = 'Normal'
      for _, range in ipairs(captures[row] or {}) do
        if col >= range[1] and col < range[2] then group = range[3] end
      end
      return group
    end
    local id = vim.fn.synIDtrans(vim.fn.synID(row + 1, col + 1, 1))
    return id ~= 0 and vim.fn.synIDattr(id, 'name') or 'Normal'
  end
  local function styled(group, muted)
    local key = (muted and 'm' or 'f') .. group
    if groups[key] then return groups[key] end
    local ok, hl = pcall(vim.api.nvim_get_hl, 0, { name = group, link = false })
    local fg = ok and hl.fg or nil
    local name = 'Tour' .. (muted and 'Muted' or 'Fragment') .. tostring(vim.fn.hlID(group))
    local style = {}
    if not muted then style.bg = '#24283b' end
    if fg then
      if muted then
        local r, g, b = bit.rshift(fg, 16), bit.band(bit.rshift(fg, 8), 255), bit.band(fg, 255)
        fg = bit.lshift(math.floor(r * 0.5 + 26 * 0.5), 16) + bit.lshift(math.floor(g * 0.5 + 27 * 0.5), 8) + math.floor(b * 0.5 + 38 * 0.5)
      end
      style.fg = fg
    end
    if ok then style.bold, style.italic, style.underline = hl.bold, hl.italic, hl.underline end
    vim.api.nvim_set_hl(0, name, style)
    groups[key] = name
    return name
  end
  if first > 0 then vim.api.nvim_buf_set_extmark(buf, namespace, 0, 0, { end_row = first, hl_group = 'TourDim', hl_eol = true, priority = 200 }) end
  if last < count then vim.api.nvim_buf_set_extmark(buf, namespace, last, 0, { end_row = count, hl_group = 'TourDim', hl_eol = true, priority = 200 }) end
  if not tree and vim.bo[buf].syntax ~= '' then
    local tick = vim.api.nvim_buf_get_changedtick(buf)
    if not syntax_spans[buf] or syntax_spans[buf].tick ~= tick then
      local found = {}
      local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
      for row, text in ipairs(lines) do
        local previous, begin = nil, 0
        for col = 0, #text do
          local group = col < #text and source_group(row - 1, col) or nil
          if group ~= previous then
            if previous and previous ~= 'Normal' then found[#found + 1] = { row - 1, begin, row - 1, col, previous } end
            previous, begin = group, col
          end
        end
      end
      syntax_spans[buf] = { tick = tick, tokens = found }
    end
    tokens = syntax_spans[buf].tokens
  end
  for _, token in ipairs(tokens) do
    local sr, sc, er, ec, group = unpack(token)
    local function mark(a, b, c, d)
      if a < c or (a == c and b < d) then
        vim.api.nvim_buf_set_extmark(buf, namespace, a, b, { end_row = c, end_col = d, hl_group = styled(group, true), priority = 210 })
      end
    end
    if sr < first then
      if er >= first then mark(sr, sc, first, 0) else mark(sr, sc, er, ec) end
    end
    if er >= last then
      if sr < last then mark(last, 0, er, ec) else mark(sr, sc, er, ec) end
    end
  end
  local fragments, height = {}, 0
  local lines = vim.api.nvim_buf_get_lines(buf, first, last, false)
  for n, text in ipairs(lines) do
    local rows, chunks, used, byte = {}, {}, 0, 0
    local function flush()
      for _, chunk in ipairs(chunks) do chunk[1] = table.concat(chunk[1]) end
      chunks[#chunks + 1] = { string.rep(' ', math.max(0, width - used)), 'TourFocus' }
      rows[#rows + 1] = chunks
      chunks, used = {}, 0
    end
    if vim.fn.strdisplaywidth(text) <= width then
      rows[1] = {}
    else
      for whitespace, word in text:gmatch('(%s*)(%S*)') do
        local initial = byte == 0
        for index, part in ipairs({ whitespace, word }) do
          if part == word and word ~= '' and used > 0 and used + vim.fn.strdisplaywidth(word) > width then flush() end
          for original in part:gmatch('[%z\1-\127\194-\244][\128-\191]*') do
            local char = original
            local cells = char == '\t' and (vim.bo[buf].tabstop - (used % vim.bo[buf].tabstop)) or vim.fn.strdisplaywidth(char)
            if index ~= 1 or initial or used + cells <= width then
              if used > 0 and used + cells > width then flush() end
              if char == '\t' then cells = vim.bo[buf].tabstop - (used % vim.bo[buf].tabstop); char = string.rep(' ', cells) end
              local group = styled(source_group(first + n - 1, byte), false)
              local previous = chunks[#chunks]
              if previous and previous[2] == group then previous[1][#previous[1] + 1] = char else chunks[#chunks + 1] = { { char }, group } end
              used = used + cells
            end
            byte = byte + #original
          end
        end
      end
      if #chunks > 0 then flush() end
    end
    fragments[n] = rows
    height = height + #rows
  end
  local function draw(offset)
    local anchor, skip = first, offset
    for n, rows in ipairs(fragments) do
      if skip >= #rows then skip = skip - #rows else anchor = first + n - 1; break end
    end
    for n, rows in ipairs(fragments) do
      local row = first + n - 1
      if row >= anchor then
        local from = row == anchor and skip + 1 or 1
        if #rows[from] > 0 then
          vim.api.nvim_buf_set_extmark(buf, namespace, row, 0, { virt_text = rows[from], virt_text_pos = 'overlay', priority = 220 })
        end
        local virtual = {}
        for i = from + 1, #rows do virtual[#virtual + 1] = rows[i] end
        if #virtual > 0 then vim.api.nvim_buf_set_extmark(buf, namespace, row, 0, { virt_lines = virtual, virt_lines_leftcol = false }) end
      end
    end
    return anchor + 1
  end
  return height, draw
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
  vim.wo.signcolumn = 'yes'
  vim.wo.wrap = false
  local columns = layout_files(card.path)
  local quote_height, draw = prepare_quote(buf, span, columns)
  local bar = warning(columns)
  for _, line in ipairs(wrap(notice, columns)) do table.insert(bar, line) end
  if index == 1 and briefs[evidence.brief] then
    for _, line in ipairs(wrap(briefs[evidence.brief], columns)) do table.insert(bar, line) end
  end
  local location = (side == 'after' and 'New version · ' or 'Old version · ')
    .. (#span.lines == 1 and 'line ' .. span.first or 'lines ' .. span.first .. '-' .. (span.first + #span.lines - 1))
    .. ' · snapshot ' .. evidence[side]:sub(1, 8)
  for _, line in ipairs(wrap(location, columns)) do table.insert(bar, line) end
  local keys = 'Space next  b back  ' .. (present(card.before) and present(card.after) and 'Tab old/new  ' or '')
    .. 'PgUp/Dn scroll  r replay  Esc explore  q quit'
  for _, line in ipairs(wrap(keys, columns)) do table.insert(bar, line) end
  local width = math.max(1, math.min(90, columns - 4))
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
    content[#content].removed_heading = true
    for _, line in ipairs(card.before.lines) do
      for _, part in ipairs(split_cells('- ' .. line:gsub('[\r\n]+$', ''), width)) do
        table.insert(content, { { part, 'TourRemoved' } })
      end
    end
  end
  local screen = math.max(1, vim.o.lines - vim.o.cmdheight - 1)
  while #title > math.max(1, screen - 3) do table.insert(content, 1, { { table.remove(title), 'TourTitle' } }) end
  local bar_limit = math.max(1, screen - #title - 2)
  while #bar > bar_limit do table.remove(bar) end
  local intro = {}
  if index == 1 then
    for _, line in ipairs(wrap(story.title, width)) do table.insert(intro, { { line, 'TourHeading' } }) end
    for _, line in ipairs(wrap(story.description, width)) do table.insert(intro, { { line, 'TourText' } }) end
    if #intro + #bar + #title + 4 > screen and screen < 23 then intro = {} end
  end
  local initial_available = screen - #bar
  local initial_gap = initial_available > #title + 2 and 1 or 0
  local paging = #intro + #title + #content + initial_gap + quote_height > initial_available
  if paging then
    local digits = #tostring(#content + quote_height)
    local reserve = '  Card page ' .. string.rep('9', digits) .. ' of ' .. string.rep('9', digits)
    if vim.fn.strdisplaywidth(bar[#bar] .. reserve) > columns and #bar < bar_limit then
      table.insert(bar, '')
    end
  end
  local available = math.max(1, screen - #bar)
  local gap = available > #title + 2 and 1 or 0
  local capacity = math.max(1, math.ceil(available / 2) - #title, available - #title - gap - quote_height)
  local ranges, first = {}, 1
  while first <= #content do
    while first <= #content and (content[first].section or content[first].blank) do first = first + 1 end
    if first > #content then break end
    local prefix = #ranges == 0 and #intro or 0
    local last = math.min(#content, first + math.max(1, capacity - prefix) - 1)
    if content[last].removed_heading and last < #content and last > first then last = last - 1 end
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
  local shown = math.max(0, available - #title - gap - last_text - (text_pages == 1 and #intro or 0))
  local code_capacity = math.max(1, available - #title - gap)
  local pages = text_pages + math.ceil(math.max(0, quote_height - shown) / code_capacity)
  total_pages = pages
  page = math.max(1, math.min(page, pages))
  if pages > 1 then
    local indicator = 'Card page ' .. page .. ' of ' .. pages
    if vim.fn.strdisplaywidth(bar[#bar] .. '  ' .. indicator) <= columns then
      bar[#bar] = bar[#bar] == '' and indicator or bar[#bar] .. '  ' .. indicator
    else
      if not _G.tour_unsaved or #bar > 1 then bar[#bar] = indicator end
    end
  end
  show_bar(bar)
  local virtual = page == 1 and intro or {}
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
  local row = draw(offset)
  show_header(buf, card.path, row, span.first + #span.lines - 1, columns)
  vim.api.nvim_buf_set_extmark(buf, namespace, row - 1, 0, { virt_lines = virtual, virt_lines_above = true, virt_lines_leftcol = true })
  for line = span.first - 1, span.first + #span.lines - 2 do
    vim.api.nvim_buf_set_extmark(buf, namespace, line, 0, { line_hl_group = 'TourFocus', sign_text = '▏', sign_hl_group = 'TourSign' })
  end
  vim.api.nvim_win_set_cursor(0, { row, 0 })
  local spare = math.max(0, available - #virtual - (quote_height - offset))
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
          explore_bar()
          set_maps()
        end
      end)
      if active then
        map('<Space>', function()
          if page < total_pages then page = page + 1
          elseif index < #cards then index = index + 1; side = 'after'; page = 1 end
          render()
        end)
        map('b', function()
          if page > 1 then page = page - 1
          elseif index > 1 then index = index - 1; side = 'after'; page = math.huge end
          render()
        end)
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
vim.api.nvim_create_autocmd('VimResized', { callback = function() if active then render() else layout_files(cards[index].path); explore_bar() end end })
