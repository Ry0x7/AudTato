import re,sys,glob,os
# independent reader: plain regex over tags, no shared code with the importer
def attrs(s): return {k.lower():v for k,_,v in re.findall(r"([\w]+)\s*=\s*(['\"])(.*?)\2",s)}
def load(p):
    t=open(p,'rb').read().decode('utf-8','replace')
    st,bu,ind,outd,lab={}, {}, {}, {}, {}
    for tag,body in re.findall(r"<(Strip|Bus|InputDev|OutputDev)\s+(index=[^>]*?)/?>",t):
        a=attrs(body); i=int(a['index'])
        if 'cell' in a: continue
        {'Strip':st,'Bus':bu,'InputDev':ind,'OutputDev':outd}[tag].setdefault(i,{}).update({k:v for k,v in a.items()})
    for n,v in re.findall(r"<Label(\w+?)>(.*?)</Label",t): lab[n]=v
    return st,bu,ind,outd,lab
if __name__=='__main__':
    for p in sorted(glob.glob(sys.argv[1]+'/*.xml')):
        st,bu,i,o,l=load(p)
        ed={3:'Standard',5:'Banana',8:'Potato'}.get(max(st or [0]),'?')
        nd=[k for k,a in st.items() if 'layer1' in a and any(float(a[f'layer{n}'])!=float(a.get('dblevel',0)) for n in range(1,9))]
        print(f"{os.path.basename(p):18} {ed:9} strips {sorted(st)} buses {sorted(bu)} in {len(i)} out {len(o)} busa2={'busa2' in next(iter(st.values()),{})} layer!=dblevel {nd} newer={'vaio' in next(iter(st.values()),{})}")
