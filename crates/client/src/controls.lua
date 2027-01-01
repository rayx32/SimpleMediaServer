-- The player owns its video surface. These menus draw directly on mpv's OSD.
local mp = require 'mp'
local utils = require 'mp.utils'
local exe = os.getenv('SM_EXEC')
local overlay = mp.create_osd_overlay('ass-events')
local shade = mp.create_osd_overlay('ass-events')
overlay.z, shade.z = 1, 0
-- On Pi 4K a visible Wayland OSD adds a display-sized surface even if
-- the only thing drawn is a small transport bar.
local paused_controls = os.getenv('SM_PAUSED_CONTROLS')=='1'
local resume_menu, focus, hover, opened = false, 1, nil, nil
local panel, rows, choice, message, until_time = nil, {}, 1, '', 0
local position, duration, started, done = 0, 0, false, false
local current_request = 0
local draw
local timer = mp.add_timeout(0, function() draw() end)
local function redraw(delay)
    timer:kill()
    timer.timeout=delay or 0
    timer:resume()
end
local function clear(layer)
    if layer.data~='' then layer.data='' layer:update() end
end
local function hide_controls()
    opened,hover=nil,nil
    clear(overlay)
    clear(shade)
end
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
    redraw()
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
local function close(resume)
    current_request = current_request+1
    panel, rows, on_back=nil, {}, nil
    message=''
    until_time=mp.get_time()+2
    if resume_menu or resume then
        if paused_controls then hide_controls() end
        mp.set_property_bool('pause',false)
    end
    resume_menu=false
    redraw()
end
-- Preserve the episode prefix and language/extension without splitting UTF-8.
local function shorten(s,limit)
    if #s<=limit then return s end
    local tail=math.min(20,math.floor(limit/2))
    local first=s:sub(1,limit-tail-4):gsub('[\194-\244][\128-\191]*$','')
    local last=s:sub(-tail):gsub('^[\128-\191]+','')
    return first..'…'..last
end
local function row(label,go)
    rows[#rows+1] = {label=shorten(label,76),go=go}
end
local function menu(s,back)
    -- Nested menus share one pause. Back never resumes a video the
    -- viewer had already paused, including after a controller disconnect.
    if paused_controls and not panel and not mp.get_property_bool('pause') then
        resume_menu=mp.set_property_bool('pause',true)
    end
    current_request = current_request + 1
    panel, rows, choice, message=shorten(s,54), {}, 1, ''
    on_back=back
    redraw()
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
            if not auto then
                menu('Subtitles')
                row(err or 'No matching subtitles',close)
            end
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
-- One row, shared by focus navigation, pointer hit testing and drawing.
local actions={'toggle-pause','rewind','forward','mute','stop','fullscreen','menu'}
local function centers(w)
    return {78,164,238,322,w-226,w-152,w-78}
end
local function input(a)
    redraw()
    hover=nil
    until_time=mp.get_time()+3
    message=''
    if panel and a=='toggle-pause' then a='ok' end
    if not panel and mp.get_property_bool('pause') then
        if a=='left' or a=='right' then
            focus=(focus-1+(a=='left' and -1 or 1))%#actions+1
            return
        end
        if a=='ok' then a=actions[focus] end
    end
    if a=='fullscreen' then mp.commandv('cycle','fullscreen') return end
    if a=='stop' then save() mp.commandv('quit') return end
    if a=='disconnect' then
        resume_menu=false
        mp.set_property_bool('pause',true)
        tell('Controller disconnected · Paused')
        return
    end
    if a=='subs' or a=='play' then tracks('sub') return end
    if a=='audio' or a=='search' then tracks('audio') return end
    if a=='menu' then
        menu('Playback')
        row('Resume',function()close(true)end)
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
    elseif a=='ok' or a=='toggle-pause' then
        if paused_controls and mp.get_property_bool('pause') then hide_controls() end
        mp.commandv('cycle','pause')
    elseif a=='back' then input('stop')
    elseif a=='rewind' or a=='left' then seek(-10)
    elseif a=='forward' or a=='right' then seek(10)
    elseif a=='prev' or a=='next' then
        local n=a=='prev' and -1 or 1
        if mp.get_property_number('chapters',0)>0 then mp.commandv('add','chapter',tostring(n)) else seek(60*n) end
    elseif a=='mute' then mp.commandv('cycle','mute')
    elseif a=='louder' or a=='softer' or a=='up' or a=='down' then
        mp.commandv('add','volume',(a=='louder' or a=='up') and '4' or '-4')
        mp.set_property_bool('mute',false)
    end
end

-- Use ASS paths for the icons so all input methods see the same controls,
-- including on installations without a symbol font.
local mint, white, navy = 'BCE88C', 'FFFFFF', '211409'
local function path(lines,x,y,color,shape,alpha)
    lines[#lines+1]=string.format('{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H%s&\\1a&H%02X&\\p1}%s',
        math.floor(x),math.floor(y),color,alpha or 0,shape)
end
local function rect(w,h)
    return string.format('m 0 0 l %d 0 %d %d 0 %d',w,w,h,h)
end
local function circle(r)
    local c=math.floor(.5523*r+.5)
    local a,b,d=r-c,r+c,2*r
    return string.format('m %d 0 b %d 0 %d %d %d %d %d %d %d %d %d %d %d %d 0 %d 0 %d 0 %d %d 0 %d 0',
        r,b,d,a,d,r,d,b,b,d,r,d,a,d,b,r,a,a,r)
end
local button,thumb,dot=circle(28),circle(8),circle(3)
local icons={
    play='m 0 0 l 0 26 21 13',
    pause='m 0 0 l 7 0 7 24 0 24 m 14 0 l 21 0 21 24 14 24',
    speaker='m 0 8 l 6 8 15 0 15 28 6 20 0 20',
    sound='m 0 6 b 5 10 5 16 0 20 l 2 22 b 9 17 9 9 2 4 m 5 2 b 13 8 13 18 5 24 l 7 26 b 17 19 17 7 7 0',
    muted='m 0 2 l 2 0 7 5 12 0 14 2 9 7 14 12 12 14 7 9 2 14 0 12 5 7',
    windowed='m 0 7 l 7 7 7 0 10 0 10 10 0 10 m 17 0 l 20 0 20 7 27 7 27 10 17 10 m 0 13 l 10 13 10 23 7 23 7 16 0 16 m 17 13 l 27 13 27 16 20 16 20 23 17 23',
    fullscreen='m 0 10 l 0 0 10 0 10 3 3 3 3 10 m 17 0 l 27 0 27 10 24 10 24 3 17 3 m 0 13 l 3 13 3 20 10 20 10 23 0 23 m 17 20 l 24 20 24 13 27 13 27 23 17 23',
    rewind='m 0 0 l 4 0 4 5 b 14 -4 31 3 31 16 31 35 5 37 1 21 l 4 20 b 8 33 28 30 28 16 28 6 15 0 7 8 l 12 8 12 11 0 11',
    forward='m 31 0 l 27 0 27 5 b 17 -4 0 3 0 16 0 35 26 37 30 21 l 27 20 b 23 33 3 30 3 16 3 6 16 0 24 8 l 19 8 19 11 31 11',
}
local function gradient(width,height)
    if shade.data~='' and shade.res_x==width and shade.res_y==height then return end
    shade.res_x,shade.res_y=width,height
    local lines={}
    -- Cache the stationary gradient separately from the moving controls.
    local strip=rect(width,4)
    for i=0,71 do
        local t=(i+.5)/72
        path(lines,0,height-288+i*4,'170F08',strip,255-math.floor(248*t*(2-t)))
    end
    shade.data=table.concat(lines,'\n')
    shade:update()
end

local function volume_max()
    return mp.get_property_number('volume-max',100)
end
local function transport(lines,w,h,paused,now)
    gradient(w,h)
    opened=opened or now
    -- A single short ease out. Once settled, paused controls stay still.
    local t=math.min(1,(now-opened)/.16)
    local ease=(1-t)^3
    local y=h-58+math.floor(18*ease)
    local alpha=math.floor(140*ease)
    local function icon(x,dy,color,shape)
        path(lines,x,y+dy,color,shape,alpha)
    end
    local function label(x,dy,anchor,color,size,s,clip)
        lines[#lines+1]=string.format('{%s\\q2\\an%d\\pos(%d,%d)\\fnDejaVu Sans\\fs%d\\b1\\bord0\\shad0\\1c&H%s&\\1a&H%02X&}%s',
            clip or '',anchor,x,y+dy,size,color,alpha,clean(s))
    end
    local function slider(x,dy,len,value)
        local filled=math.floor(len*math.max(0,math.min(1,value)))
        icon(x,dy-3,'796958',rect(len,6))
        if filled>0 then icon(x,dy-3,mint,rect(filled,6)) end
        icon(x+filled-8,dy-8,mint,thumb)
    end
    local title=mp.get_property('media-title','')
    label(50,-100,4,white,30,shorten(title,math.floor((w-365)/20)),
        string.format('\\clip(0,0,%d,%d)',w-330,h))
    label(w-50,-100,6,white,24,clock(position)..'   /   '..clock(duration))
    slider(50,-58,w-100,position/math.max(1,duration))

    local xs=centers(w)
    local selected=hover or focus
    local function tint(i) return selected==i and navy or white end
    icon(xs[selected]-28,-28,mint,button)
    icon(xs[1]-(paused and 8 or 10),-12,tint(1),paused and icons.play or icons.pause)
    for i=2,3 do
        icon(xs[i]-16,-16,tint(i),i==2 and icons.rewind or icons.forward)
        label(xs[i],1,5,tint(i),13,'10')
    end
    local muted=mp.get_property_bool('mute')
    icon(xs[4]-16,-14,tint(4),icons.speaker)
    icon(xs[4]+3,muted and -7 or -13,tint(4),muted and icons.muted or icons.sound)
    slider(xs[4]+42,0,118,muted and 0 or mp.get_property_number('volume',0)/volume_max())
    icon(xs[5]-10,-10,tint(5),rect(20,20))
    icon(xs[6]-13,-11,tint(6),mp.get_property_bool('fullscreen') and icons.windowed or icons.fullscreen)
    for dx=-11,11,11 do icon(xs[7]+dx-3,-3,tint(7),dot) end
    if t<1 then redraw(.032)
    elseif not paused then redraw(.2)
    elseif message~='' and until_time>now then redraw(until_time-now) end
end

-- Redrawing a full-screen menu at 4K is expensive, especially if a rising
-- drop count invalidates it on every timer tick. Keep input responsive and
-- sample only the statistics once per second.
local next_stats, drops, rates = 0, '', ''
local function geometry(w,h)
    local height=math.max(720,math.ceil(900*h/w))
    return math.floor(height*w/h+.5),height
end
draw=function()
    local now=mp.get_time()
    local paused=mp.get_property_bool('pause')
    if not panel and not paused and (paused_controls or until_time<=now) then
        hide_controls()
        return
    end
    local w,h=mp.get_osd_size()
    if not w or w<=0 or h<=0 then return end
    local width,height=geometry(w,h)
    if panel then
        opened,hover=nil,nil
        clear(shade)
        width,height=math.floor(720*w/h+.5),720
    end
    overlay.res_x,overlay.res_y=width,height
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
            if paused or now>=next_stats then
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
        text(60,647,'‹   Back',23,false)
        if #rows>0 then text(width-172,647,choice..' / '..#rows,23,false) end
        if not paused and panel=='Playback' then redraw(1)
        elseif message~='' and until_time>now then redraw(until_time-now) end
    else
        transport(lines,width,height,paused,now)
    end
    if message~='' and until_time>now then text(50,9,message,24,true) end
    local content=table.concat(lines,'\n')
    if content~=overlay.data then overlay.data=content overlay:update() end
end
local function pointer()
    local w,h=mp.get_osd_size()
    if not w or w<=0 or h<=0 then return end
    local x,y=mp.get_mouse_pos()
    if panel then return 'panel',x*720/h,y*720/h end
    if not opened then return end
    local width,height=geometry(w,h)
    x,y=x*width/w,y*height/h
    local xs=centers(width)
    if math.abs(y-(height-116))<=20 and x>=40 and x<=width-40 then
        return 'seek',math.max(0,math.min(1,(x-50)/(width-100)))
    end
    if math.abs(y-(height-58))<=32 then
        for i,cx in ipairs(xs) do
            if math.abs(x-cx)<=32 then return 'button',i end
        end
        if x>=xs[4]+34 and x<=xs[4]+168 then
            return 'volume',math.max(0,math.min(1,(x-xs[4]-42)/118))
        end
    end
end
local function mouse()
    local kind,x,y=pointer()
    if kind=='panel' then
        local index=math.floor((choice-1)/8)*8+math.floor((y-122)/55)+1
        if y>=610 then input('back') elseif y>=122 and y<562 and rows[index] then choice=index input('ok') end
    elseif kind=='button' then
        input(actions[x])
        hover=x
    elseif kind=='volume' then
        mp.set_property_number('volume',volume_max()*x)
        mp.set_property_bool('mute',false)
    elseif kind=='seek' then mp.commandv('seek',100*x,'absolute-percent+exact')
    else input('toggle-pause') end
end
local function mouse_move()
    if panel or (paused_controls and not opened) then return end
    local kind,index=pointer()
    local next_hover=kind=='button' and index or nil
    if not paused_controls then until_time=mp.get_time()+3 end
    if not opened or hover~=next_hover then hover=next_hover redraw() end
end
mp.register_script_message('sm-input',input)
for key,a in pairs({SPACE='toggle-pause',ENTER='ok',ESC='back',BS='back',s='subs',S='subs',a='audio',A='audio',q='stop',LEFT='left',RIGHT='right',UP='up',DOWN='down',PGUP='prev',PGDWN='next',F1='menu',MBTN_RIGHT='back',MBTN_BACK='back',WHEEL_UP='louder',WHEEL_DOWN='softer'}) do
    local act=a
    mp.add_forced_key_binding(key,'sm-'..key,function() input(act) end)
end
mp.add_forced_key_binding('F11','sm-fullscreen',function()input('fullscreen')end)
mp.add_forced_key_binding('MBTN_LEFT','sm-click',mouse)
mp.add_forced_key_binding('MBTN_LEFT_DBL','sm-dbl',function()mp.commandv('cycle','fullscreen')end)
mp.add_forced_key_binding('MOUSE_MOVE','sm-move',mouse_move)
mp.observe_property('osd-dimensions','native',function() redraw() end)
local function refresh_visible()
    if opened and mp.get_property_bool('pause') then redraw() end
end
mp.observe_property('fullscreen','bool',refresh_visible)
mp.observe_property('volume','number',refresh_visible)
mp.observe_property('mute','bool',refresh_visible)
mp.observe_property('time-pos','number',function(_,v) if v then position=v end end)
mp.observe_property('duration','number',function(_,v) if v then duration=v end end)
mp.observe_property('pause','bool',function(_,v)
    focus,hover=1,nil
    if v and not resume_menu then save() end
    if not v and paused_controls and not panel then hide_controls() end
    redraw()
end)
local function start_playback(direct)
    started=true
    if not paused_controls and not direct then until_time=mp.get_time()+3 end
    redraw()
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
    refresh_visible()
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
