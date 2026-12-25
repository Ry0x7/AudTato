# temporary: real-looking devices in the mock backend, for pictures only
import sys,re
p=sys.argv[1]+'/src/audio/mock.rs'
s=open(p).read()
a=s.index("        let names: [(&str, &str, AudioDirection, bool, bool); 11] = ["); b=s.index("        ];\n",a)+len("        ];\n")
rows=[("mock-mic","Microphone (Elgato Wave:3)","Input",1),("mock-default-input","Microphone Array (Realtek(R) Audio)","Input",0),("vm-out","Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)","Input",0),
("mock-headphones","Headphones (USB Audio)","Output",1),("mock-speakers","Speakers (Realtek(R) Audio)","Output",0),
("wl-system","System (Elgato Virtual Audio)","Output",0),("wl-chat","Voice Chat (Elgato Virtual Audio)","Output",0),("wl-game","Game (Elgato Virtual Audio)","Output",0),("wl-music","Music (Elgato Virtual Audio)","Output",0),("wl-web","Browser (Elgato Virtual Audio)","Output",0),
("vm-in","Voicemeeter Input (VB-Audio Voicemeeter VAIO)","Output",0),("vm-aux","Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)","Output",0)]
t="        let names: [(&str, &str, AudioDirection, bool, bool); %d] = [\n"%len(rows)
for i,n,d,de in rows: t+=f'            ("{i}", "{n}", AudioDirection::{d}, {str(bool(de)).lower()}, {str("Elgato" in n).lower()}),\n'
s=s[:a]+t+"        ];\n"+s[b:]
open(p,'w').write(s)
