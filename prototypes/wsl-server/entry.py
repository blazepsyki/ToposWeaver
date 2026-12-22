# 받은 글자와 조합 중 글자, 키를 기록하는 시험용 입력 창
import gi, os, sys
gi.require_version('Gtk','3.0')
from gi.repository import Gtk, Gdk, Pango
log=open(os.path.expanduser('~/entry-%s.log'%sys.argv[1]),'w',buffering=1)
w=Gtk.Window(title='한글 입력 시험'); w.set_default_size(700,260); w.move(60,60)
b=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=8,margin=12); w.add(b)
b.pack_start(Gtk.Label(label='여기에 입력하십시오. 한/영 전환과 한자 변환을 확인합니다. (%s)'%sys.argv[1]),False,False,0)
v=Gtk.TextView(); v.override_font(Pango.FontDescription('NanumGothic 28')); b.pack_start(v,True,True,0)
buf=v.get_buffer()
buf.connect('changed',lambda *_:log.write('text %r\n'%buf.get_text(*buf.get_bounds(),True)))
v.connect('preedit-changed',lambda _,s:log.write('preedit %r\n'%s))
def key(_,e): log.write('%s %s hw=%d\n'%('press' if e.type==Gdk.EventType.KEY_PRESS else 'release',Gdk.keyval_name(e.keyval),e.hardware_keycode))
v.connect('key-press-event',key); v.connect('key-release-event',key)
w.connect('destroy',Gtk.main_quit); w.show_all(); v.grab_focus(); log.write('ready\n'); Gtk.main()
