# Independent check: reads the xml with its own regex reader, then compares with what AudTato made of it.
import sys,os,json,glob
sys.path.insert(0,os.path.dirname(os.path.abspath(sys.argv[0])))
from readvm import load
D=sys.argv[2]
def devs(p):
    st,bu,i,o,l=load(p); out=[]
    for kind,m in(('in',i),('out',o)):
        for k,a in m.items():
            n=a.get('name','-').strip()
            if n in('-',''): continue
            full=n
            if a.get('type')=='1' and n.count('(')>n.count(')'): full=n+' Device)'   # MME cuts names at 31 characters; Windows lists them whole
            if a.get('type')=='256' : continue
            out.append(f'{kind}\t{kind}:{n.lower()}\t{full}')
    return list(dict.fromkeys(out))
if sys.argv[1]=='devices':
    for p in glob.glob(D+'/*.xml'): open(p[:-3]+'dev','w').write('\n'.join(devs(p)))
    sys.exit()
if sys.argv[1]=='state':   # compare.py state <file.xml> <state.json>
    m=json.load(open(sys.argv[3],encoding='utf-8')); m=m.get('mixer',m); import shutil,tempfile
    D=tempfile.mkdtemp(); shutil.copy(sys.argv[2],D+'/window.xml'); st,bu,i,o,l=load(sys.argv[2]); ed={3:'Voicemeeter',5:'Voicemeeter Banana',8:'Voicemeeter Potato'}[max(st)]
    json.dump(dict(app=ed,channels=m['channels'],master=m['master'],mixes=m['custom_mixes'],buses=len(bu),not_carried=[]),open(D+'/window.json','w'))
EXTRA={'Standard':[],'Banana':[('A2','busa2',2),('A3','busa3',3),('B2','busb2',5)],'Potato':[('A2','busa2',2),('A3','busa3',3),('A4','busa4',4),('A5','busa5',5),('B2','busb2',7),('B3','busb3',8)]}
tot={}
for p in sorted(glob.glob(D+'/*.xml')):
    n=os.path.basename(p)[:-4]; st,bu,i,o,l=load(p); r=json.load(open(p[:-3]+'json')); bad=[]; checks=0
    ed={3:'Standard',5:'Banana',8:'Potato'}.get(max(st or [0]),'none')
    def eq(what,want,got):
        global checks_; nonlocal_[0]+=1
        ok=abs(want-got)<0.006 if isinstance(want,float) else want==got
        if not ok: bad.append(f'{what}: file {want!r}, AudTato {got!r}')
    nonlocal_=[0]
    if 'error' in r: print(f'{n:20} {ed:9} not opened: {r["error"]}'); continue
    hw={'Standard':2,'Banana':3,'Potato':5}[ed]; vb1={'Standard':2,'Banana':4,'Potato':6}[ed]
    eq('edition',{'Standard':'Voicemeeter','Banana':'Voicemeeter Banana','Potato':'Voicemeeter Potato'}[ed],r['app'])
    eq('channels',len(st),len(r['channels'])); eq('buses',len(bu)+(1 if ed=='Standard' and o.get(2,{}).get('name','-').strip() not in('-','') else 0),r['buses'])
    mix={m['name'].split(' ')[0]:m for m in r['mixes']}
    dl={x.split('\t')[1] for x in devs(p)}
    used_in=set()
    for (k,a),c in zip(sorted(st.items()),r['channels']):
        w=f'strip {k}'
        lab=(l.get(f'VirtualStrip{k-hw}') if k>hw else l.get(f'Strip{k}')) or ''
        lab=lab.strip()
        if lab: eq(w+' name',lab[:48].strip(),c['name'])
        else: eq(w+' default name',True,c['name'] in(f'HW Input {k}','VAIO','VAIO Aux','VAIO 3'))
        g=float(a.get('dblevel',0)); lay=lambda b: float(a.get(f'layer{b}',g))
        eq(w+' level A1',lay(1),float(c['monitor_gain_db'])); eq(w+' level B1',lay(vb1),float(c['stream_gain_db']))
        m=a.get('mute','0')=='1'; eq(w+' mute',m,c['monitor_muted']); eq(w+' mute B1',m,c['stream_muted'])
        eq(w+' solo',a.get('solo','0')=='1',c['solo']); eq(w+' mono',a.get('mono','0')=='1',c['mono'])
        if 'busa' in a and not (k==hw+1 and any('straight from Windows' in x for x in r['not_carried'])): eq(w+' to A1',a['busa']=='1',c['route_to_monitor'])
        if 'busb' in a: eq(w+' to B1',a['busb']=='1',c['route_to_stream'])
        sends={next(m['name'] for m in r['mixes'] if m['id']==s['mix_id']).split(' ')[0]:s for s in c['custom_sends']}
        ex=EXTRA[ed]
        if ed=='Standard' and o.get(2,{}).get('name','-').strip() not in('-',''): ex=[('A2','busa',1)]
        for name,attr,b in ex:
            want=a.get(attr,'0')=='1'
            if name in sends:
                eq(f'{w} to {name}',want,sends[name]['routed']); eq(f'{w} level {name}',lay(b),float(sends[name]['gain_db'])); eq(f'{w} mute {name}',m,sends[name]['muted'])
            else: eq(f'{w} to {name} (mix left out)',False,want)
        dn=i.get(k,{}).get('name','-').strip().lower(); src=c['source']; t=json.dumps(src)
        if k<=hw:
            if 'in:'+dn in dl and dn not in used_in: eq(w+' device',True,'in:'+dn in json.loads(t).get('device_id','') if isinstance(src,dict) else False); used_in.add(dn)
            elif dn in('-',''): eq(w+' no device',True,'InputDevice' not in t and 'input_device' not in t)
    for b,a in bu.items():
        if ed=='Standard': tgt={1:'A1',2:'B1'}[b]
        else: tgt={1:'A1',vb1:'B1'}.get(b) or next(x[0] for x in EXTRA[ed] if x[2]==b)
        if tgt=='A1': t=r['master']['monitor']
        elif tgt=='B1': t=r['master']['stream']
        else: t=mix.get(tgt)
        g=float(a.get('dblevel',0)); mu=a.get('mute','0')=='1'
        if t is None: eq(f'bus {tgt} left out',(0.0,False),(g,mu)); continue
        eq(f'bus {tgt} level',g,float(t['gain_db'])); eq(f'bus {tgt} mute',mu,t['muted'])
    for k,a in o.items():
        dn=a.get('name','-').strip().lower()
        if 'out:'+dn in dl:
            t=r['master']['monitor'] if k==1 else mix.get(f'A{k}')
            eq(f'A{k} device','out:'+dn,t and t['output_device_id'])
    blab={}
    na=vb1-1
    for b in bu:
        nm=(l.get(f'VirtualBus{b-na}') if b>na else l.get(f'Bus{b}')) or ''
        id_=f'B{b-na}' if b>na else f'A{b}'
        have={'A1':r['master'].get('monitor_label'),'B1':r['master'].get('stream_label')}.get(id_) or (mix.get(id_) or {}).get('name')
        if have is not None and nm.strip(): eq(f'bus {id_} name',f'{id_} {nm.strip()}'[:40],have)
    e=tot.setdefault(ed,[0,0,0]); e[0]+=1; e[1]+=nonlocal_[0]; e[2]+=len(bad)
    print(f'{n:20} {ed:9} {len(r["channels"])} in {len(bu)} out  {nonlocal_[0]:3} checks  {len(bad)} wrong')
    for x in bad: print('      ',x)
print(tot); sys.exit(any(v[2] for v in tot.values()))
