-- The player owns its video surface. These menus draw directly on mpv's OSD.
local mp = require 'mp'
local utils = require 'mp.utils'
local exe = os.getenv('SM_EXEC')
local overlay = mp.create_osd_overlay('ass-events')
local panel, rows, choice, message, until_time = nil, {}, 1, '', 0
local position, duration, started, done = 0, 0, false, false
local current_request = 0
local track_dir = os.getenv('SM_TRACK_DIR')
local direct_pending
if track_dir and os.getenv('SM_PI4_DIRECT')=='1' then
    -- mpv 0.35's DMA-BUF output has no OSD or subtitles. Keep the normal
    -- GPU output on older builds and on builds missing this driver.
    local major,minor=mp.get_property('mpv-version',''):match('(%d+)%.(%d+)')
    if major and (tonumber(major)>0 or tonumber(minor)>=36) then
        mp.add_hook('on_preloaded',50,function()
            -- Try sending decoded buffers straight to the compositor. A
            -- successful VO init alone doesn't guarantee it accepts them.
            local path=utils.join_path(track_dir,'direct-pending')
            local marker=io.open(path,'w')
            if not marker then return end
            marker:close()
            if mp.set_property('hwdec','drm') and mp.set_property('vo','dmabuf-wayland') then
                direct_pending=path
                io.stderr:write('mpv trying direct 4K output (dmabuf-wayland)\n')
            else
                mp.set_property('hwdec','drm-copy')
                mp.set_property('vo','gpu,')
                os.remove(path)
            end
        end)
    end
end
local sidecars, labels = {}, {}
local manifest = track_dir and io.open(utils.join_path(track_dir,'sidecars.json'),'r')
if manifest then
    sidecars = utils.parse_json(manifest:read('*a')) or {}
    manifest:close()
    for _,file in ipairs(sidecars) do labels[file.path] = file.label end
end
local function clean(s)
    return tostring(s):gsub('[{}\\\r\n]', ' ')
end
local function clock(n)
    n = math.floor(n)
    return string.format('%d:%02d:%02d', math.floor(n/3600), math.floor(n/60)%60, n%60)
end
local function tell(s)
    message = clean(s)
    until_time = mp.get_time() + 4
end
local function run(args, callback)
    table.insert(args, 1, 'bridge')
    table.insert(args, 1, exe)
    local command = {name='subprocess', args=args, capture_stdout=true, capture_stderr=true, playback_only=false}
    if not callback then return mp.command_native(command) end
    mp.command_native_async(command, function(ok, r)
        if not ok or r.status~=0 then
            callback(nil, (r and r.stderr or 'Request failed'):gsub('^Error: ', ''))
        else callback(utils.parse_json(r.stdout)) end
    end)
end
local function save()
    if started then
        position = mp.get_property_number('time-pos',position)
        duration = mp.get_property_number('duration',duration)
        run({'save',tostring(position),tostring(duration),tostring(done)})
    end
end
local on_back
local function close()
    current_request = current_request+1
    panel, rows, on_back=nil, {}, nil
    message=''
    until_time=mp.get_time()+2
end
-- Preserve the episode prefix and language/extension without splitting UTF-8.
local function shorten(s,limit)
    if #s<=limit then return s end
    local first=s:sub(1,limit-24):gsub('[\194-\244][\128-\191]*$','')
    local last=s:sub(-20):gsub('^[\128-\191]+','')
    return first..'…'..last
end
local function row(label,go)
    rows[#rows+1] = {label=shorten(label,76),go=go}
end
local function menu(s,back)
    current_request = current_request + 1
    panel, rows, choice, message=shorten(s,54), {}, 1, ''
    on_back=back
end
local function select_sub(id)
    mp.set_property('sid',tostring(id))
    if id~='no' then mp.set_property_bool('sub-visibility',true) end
    close()
end
local function loaded_sub(path)
    for _,t in ipairs(mp.get_property_native('track-list',{})) do
        if t.type=='sub' and t['external-filename']==path then return t.id end
    end
end
local function load_sub(path,title)
    local id=loaded_sub(path)
    if id then select_sub(id) return end
    current_request=current_request+1
    local request=current_request
    tell('Loading subtitles…')
    -- Attach first, then select only if the viewer is still waiting for it.
    mp.command_native_async({'sub-add',path,'auto',title},function(ok)
        if request~=current_request then return end
        local added=ok and loaded_sub(path)
        if not added then tell('Unable to load this subtitle') return end
        select_sub(added)
        tell('Subtitles added')
    end)
end
local function download(hit)
    tell('Downloading subtitles…')
    local request=current_request+1
    current_request=request
    run({'get',tostring(hit.id),hit.name},function(r,err)
        if current_request~=request then return end
        if not r then tell(err) return end
        load_sub(r.path,hit.name)
    end)
end
local function find(auto)
    if not auto then menu('Finding subtitles…') end
    local request=current_request
    run({'find'},function(r,err)
        if current_request~=request then return end
        if not r or #r==0 then
            if not auto then close() tell(err or 'No matching subtitles') end
            return
        end
        if auto then
            if #r==1 then download(r[1]) end
            return
        end
        menu('Choose a release')
        for _,hit in ipairs(r) do
            local pick=hit
            row(hit.name,function()download(pick)end)
        end
    end)
end
local extensions={srt=true,ass=true,ssa=true,vtt=true,sub=true,idx=true,sup=true,smi=true}
local function browse(dir,back)
    local files=utils.readdir(dir,'files')
    if not files then tell('Cannot open this folder') return end
    local folders=utils.readdir(dir,'dirs') or {}
    table.sort(files)
    table.sort(folders)
    local parent,name=utils.split_path(dir:gsub('[/\\]+$',''))
    menu('Subtitle file   /   '..(name~='' and name or dir),back)
    if parent~='' and parent~=dir then
        row('↑   Parent folder',function() browse(parent,back) end)
    end
    for _,file in ipairs(files) do
        local ext=file:lower():match('%.([^%.]+)$')
        if extensions[ext] and file:sub(1,1)~='.' then
            row(file,function() load_sub(utils.join_path(dir,file),file) end)
        end
    end
    for _,folder in ipairs(folders) do
        if folder:sub(1,1)~='.' then
            row(folder..'/',function() browse(utils.join_path(dir,folder),back) end)
        end
    end
    if #rows==0 then row('No subtitle files',back) end
end
local languages={
    en='English',eng='English',es='Spanish',spa='Spanish',fr='French',fre='French',fra='French',
    de='German',ger='German',deu='German',it='Italian',ita='Italian',pt='Portuguese',por='Portuguese',
    nl='Dutch',dut='Dutch',nld='Dutch',ja='Japanese',jpn='Japanese',hi='Hindi',hin='Hindi',
    si='Sinhala',sin='Sinhala',zh='Chinese',zho='Chinese',chi='Chinese',ko='Korean',kor='Korean',
    ta='Tamil',tam='Tamil'
}
local function file_label(label)
    return 'File   ·   '..label:gsub('^%a+',function(word)
        return languages[word] or word:gsub('^%l',string.upper)
    end)
end
local function tracks(kind)
    menu(kind=='sub' and 'Subtitles' or 'Audio')
    local list=mp.get_property_native('track-list',{})
    if kind=='audio' then
        for _,t in ipairs(list) do
            if t.type=='audio' then
                local label=(t.selected and '✓  ' or '')..(t.lang or '')..'  '..(t.title or t.codec or 'Track')..'   #'..t.id
                row(label,function() mp.set_property('aid',tostring(t.id)) close() end)
            end
        end
        return
    end
    local active=mp.get_property_number('sid')
    row((not active and '✓  ' or '')..'Subtitles off',function() select_sub('no') end)
    local loaded={}
    for _,t in ipairs(list) do
        if t.type=='sub' then
            local path=t['external-filename']
            local label=t.title or t.codec or 'Track'
            if path then
                loaded[path]=true
                if track_dir and path:sub(1,#track_dir)==track_dir then
                    label='Downloaded   ·   '..label
                else
                    label=file_label(labels[path] or label)
                end
            else
                local lang=languages[t.lang] or t.lang
                if lang and not label:lower():find(lang:lower(),1,true) then
                    label=lang..'   ·   '..label
                end
                label='Embedded   ·   '..label
                if t.forced then label=label..'   ·   Forced' end
            end
            row((active==t.id and '✓  ' or '')..label..'   #'..t.id,function() select_sub(t.id) end)
            if active==t.id then choice=#rows end
        end
    end
    for _,file in ipairs(sidecars) do
        if not loaded[file.path] then
            row(file_label(file.label),function() load_sub(file.path,file.label) end)
        end
    end
    row('Browse subtitle files…',function()
        local dir
        if os.getenv('SM_TUNNEL_PORT') then
            dir=os.getenv('HOME') or os.getenv('USERPROFILE') or mp.get_property('working-directory')
        else
            dir=utils.split_path(mp.get_property('path'))
        end
        browse(dir,function() tracks('sub') end)
    end)
    row('Find online',function() find(false) end)
    row('Timing   − 0.1s',function() mp.commandv('add','sub-delay','-0.1') tell('Delay '..mp.get_property('sub-delay')..'s') end)
    row('Timing   + 0.1s',function() mp.commandv('add','sub-delay','0.1') tell('Delay '..mp.get_property('sub-delay')..'s') end)
end
local function seek(n) mp.commandv('seek',tostring(n),'relative') end
local function video_status()
    -- hwdec is the request. hwdec-current reflects the decoder after fallback.
    local hw=mp.get_property('hwdec-current')
    local codec=mp.get_property('video-format','Video'):upper()
    if codec=='H264' then codec='H.264' end
    local software=hw=='no' or hw=='false'
    local decoder='Waiting for decoder'
    if software then decoder='Software decoding'
    elseif hw then decoder='Hardware decoding   ·   '..hw end
    return string.format('%s×%s   ·   %s   ·   %s   ·   Video output (%s)',
        mp.get_property('width','?'),mp.get_property('height','?'),
        codec,decoder,mp.get_property('current-vo','?')),software
end
local function input(a)
    if a=='fullscreen' then mp.commandv('cycle','fullscreen') return end
    until_time=mp.get_time()+3
    message=''
    if a=='stop' then save() mp.commandv('quit') return end
    if a=='disconnect' then mp.set_property_bool('pause',true) tell('Controller disconnected · Paused') return end
    if a=='subs' or a=='play' then tracks('sub') return end
    if a=='audio' or a=='search' then tracks('audio') return end
    if a=='menu' then
        menu('Playback')
        row('Resume',function()close() mp.set_property_bool('pause',false)end)
        row('Full screen',function()close() mp.commandv('cycle','fullscreen')end)
        row('Subtitles',function()tracks('sub')end)
        row('Audio',function()tracks('audio')end)
        row('Stop',function()input('stop')end)
        return
    end
    if panel then
        if a=='back' then (on_back or close)()
        elseif a=='next' or a=='prev' then choice=math.max(1,math.min(#rows,choice+(a=='next' and 8 or -8)))
        elseif a=='down' or a=='right' or a=='softer' then choice=math.min(#rows,choice+1)
        elseif a=='up' or a=='left' or a=='louder' then choice=math.max(1,choice-1)
        elseif a=='ok' and rows[choice] then rows[choice].go() end
    elseif a=='ok' then mp.commandv('cycle','pause')
    elseif a=='back' then input('stop')
    elseif a=='right' or a=='left' then seek(a=='left' and -10 or 10)
    elseif a=='prev' or a=='next' then
        local n=a=='prev' and -1 or 1
        if mp.get_property_number('chapters',0)>0 then mp.commandv('add','chapter',tostring(n)) else seek(60*n) end
    elseif a=='louder' or a=='softer' or a=='up' or a=='down' then
        mp.commandv('add','volume',(a=='louder' or a=='up') and '4' or '-4')
        tell('Volume '..math.floor(mp.get_property_number('volume'))..'%')
    end
end
-- Redrawing a full-screen menu at 4K is expensive, especially if a rising
-- drop count invalidates it on every timer tick. Keep input responsive and
-- sample only the statistics once per second.
local next_stats, drops, rates = 0, '', ''
local function draw()
    local now=mp.get_time()
    if not panel and until_time<=now and not mp.get_property_bool('pause') then
        if overlay.data~='' then overlay.data='' overlay:update() end
        return
    end
    local w,h=mp.get_osd_size()
    if not w or h<=0 then return end
    local width=720*w/h
    overlay.res_x,overlay.res_y=width,720
    local lines={}
    local function text(x,y,s,size,selected)
        lines[#lines+1]=string.format('{\\an7\\q2\\pos(%d,%d)\\fnDejaVu Sans\\fs%d\\bord3\\shad0\\1c&H%s&}%s',math.floor(x),math.floor(y),size,selected and 'BCE88C' or 'FFFFFF',clean(s))
    end
    if panel then
        lines[#lines+1]=string.format('{\\an7\\pos(0,0)\\bord0\\1c&H20150D&\\1a&H25&\\p1}m 0 0 l %d 0 %d 720 0 720',math.floor(width),math.floor(width))
        text(60,50,panel,39,true)
        local first=math.floor((math.max(1,choice)-1)/8)*8+1
        for i=first,math.min(#rows,first+7) do
            local y=135+(i-first)*55
            if choice==i then text(60,y,'❯',28,true) end
            text(94,y,rows[i].label,28,choice==i)
        end
        if panel=='Playback' then
            text(60,482,video_status(),24,true)
            if now>=next_stats then
                next_stats=now+1
                drops=string.format('Dropped frames   ·   %d at decoder   ·   %d at output',
                    mp.get_property_number('decoder-frame-drop-count',0),
                    mp.get_property_number('frame-drop-count',0))
                local fps=mp.get_property_number('container-fps',0)
                local hz=mp.get_property_number('display-fps',0)
                rates=fps>0 and string.format('Video   %.2f fps',fps) or ''
                if hz>0 then rates=rates..string.format('     Display   %.2f Hz',hz) end
            end
            text(60,524,drops,23,false)
            if rates~='' then text(60,564,rates,23,false) end
        end
        local paging=#rows>8 and 'LB / RB   Page       ' or ''
        text(60,647,'A   Select       B   Back       '..paging..choice..' / '..#rows,23,false)
    else
        local fraction=math.min(1,position/math.max(1,duration))
        local function bar(x,color)
            lines[#lines+1]=string.format('{\\an7\\pos(50,620)\\bord0\\1c&H%s&\\p1}m 0 0 l %d 0 %d 6 0 6',color,x,x)
        end
        bar(math.floor(width-100),'50453A')
        bar(math.floor((width-100)*fraction),'BCE88C')
        text(50,555,clock(position)..'    /    '..clock(duration),25,false)
        text(50,647,mp.get_property_bool('pause') and 'A    Play' or 'A    Pause',26,true)
        text(265,647,'X    Subtitles',26,false)
        text(535,647,'Y    Audio',26,false)
        text(750,647,'B    Stop',26,false)
    end
    if message~='' and until_time>now then text(50,9,message,24,true) end
    local content=table.concat(lines,'\n')
    if content~=overlay.data then overlay.data=content overlay:update() end
end
local function mouse()
    local x,y=mp.get_mouse_pos()
    local w,h=mp.get_osd_size()
    if h<=0 then return end
    x,y=x*720/h,y*720/h
    if panel then
        local index=math.floor((choice-1)/8)*8+math.floor((y-122)/55)+1
        if y>=610 then input('back') elseif y>=122 and y<562 and rows[index] then choice=index input('ok') end
    elseif y>638 then
        if x<244 then input('ok') elseif x<515 then input('subs') elseif x<736 then input('audio') else input('stop') end
    elseif y>590 then mp.commandv('seek',100*math.min(1,math.max(0,(x-50)/(720*w/h-100))),'absolute-percent')
    else input('ok') end
end
mp.register_script_message('sm-input',input)
for key,a in pairs({SPACE='ok',ENTER='ok',ESC='back',BS='back',s='subs',S='subs',a='audio',A='audio',q='stop',LEFT='left',RIGHT='right',UP='up',DOWN='down',PGUP='prev',PGDWN='next',F1='menu',MBTN_RIGHT='back',MBTN_BACK='back',WHEEL_UP='louder',WHEEL_DOWN='softer'}) do
    local act=a
    mp.add_forced_key_binding(key,'sm-'..key,function() input(act) end)
end
mp.add_forced_key_binding('F11','sm-fullscreen',function()mp.commandv('cycle','fullscreen')end)
mp.add_forced_key_binding('MBTN_LEFT','sm-click',mouse)
mp.add_forced_key_binding('MBTN_LEFT_DBL','sm-dbl',function()mp.commandv('cycle','fullscreen')end)
mp.add_forced_key_binding('MOUSE_MOVE','sm-move',function()until_time=mp.get_time()+3 end)
mp.observe_property('time-pos','number',function(_,v) if v then position=v end end)
mp.observe_property('duration','number',function(_,v) if v then duration=v end end)
mp.observe_property('pause','bool',function(_,v) if v then save() end end)
local function start_playback(direct)
    started=true
    -- Leave the video surface unobstructed for compositor scanout. The
    -- transport bar is still available immediately on input.
    if not direct then until_time=mp.get_time()+3 end
    if os.getenv('SM_AUTOSUB')=='yes' then
        if #sidecars>0 then return end
        for _,t in ipairs(mp.get_property_native('track-list',{})) do if t.type=='sub' then return end end
        find(true)
    end
end
mp.register_event('file-loaded',function()
    -- A failed direct attempt must not overwrite the resume point or
    -- trigger a second online subtitle search.
    if not direct_pending then start_playback() end
end)
local reported
mp.register_event('playback-restart',function()
    if direct_pending then
        if mp.get_property('hwdec-current')~='drm' or mp.get_property('current-vo')~='dmabuf-wayland' then
            mp.commandv('quit','2')
            return
        end
        os.remove(direct_pending)
        direct_pending=nil
        start_playback(true)
    end
    if os.getenv('SM_PI4')=='1' then
        local status,software=video_status()
        if status~=reported then
            local requested=mp.get_property('hwdec','?')
            io.stderr:write('mpv requested ',requested,'   ·   ',clean(status),'\n')
            if software and (requested=='drm-copy' or requested=='v4l2m2m-copy') then
                tell('Hardware decoding unavailable   ·   Using software')
            end
            reported=status
        end
    end
    save()
end)
mp.register_event('end-file',function(e)
    done=(e.reason=='eof' and duration>0 and position>=duration-5)
    save()
    started=false
end)
mp.register_event('shutdown',save)
mp.add_periodic_timer(10,save)
mp.add_periodic_timer(0.12,draw)
