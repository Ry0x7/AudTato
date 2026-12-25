import json,os,sys
h=sys.argv[1]
app=os.path.join(h,'AppData','Roaming'); loc=os.path.join(h,'AppData','Local','Packages','Elgato.WaveLink_g54w8ztgkx496','LocalState')
os.makedirs(app,exist_ok=True); os.makedirs(loc,exist_ok=True)
def strip(i,a1,a2,b1,b2,db,mute=0,**k):
    return f"    <Strip index='{i}' mute='{mute}' solo='0' mono='0' busa='{a1}' busa2='{a2}' busa3='0' busb='{b1}' busb2='{b2}' dblevel='{db:.2f}' dblimit='12' />\n"
vm=f"""<?xml version="1.0" encoding="utf-8"?>
<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration>
    <InputDev index='1' type='3' name="Microphone Array (Realtek(R) Audio)"/>
    <InputDev index='2' type='1' name="-"/>
    <InputDev index='3' type='1' name="-"/>
    <OutputDev index='1' type='3' name="Headphones (USB Audio)"/>
    <OutputDev index='2' type='3' name="Speakers (Desk Monitors)"/>
  </VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
  <VoiceMeeterParameters>
    <LabelStrip1>Müller's Mic</LabelStrip1>
    <LabelStrip2>Console</LabelStrip2>
    <LabelVirtualStrip1>Desktop</LabelVirtualStrip1>
    <LabelVirtualStrip2>Discord</LabelVirtualStrip2>
    <LabelBus1>Headphones</LabelBus1>
    <LabelBus2>Speakers</LabelBus2>
    <LabelVirtualBus1>Stream</LabelVirtualBus1>
    <LabelVirtualBus2>Mic only</LabelVirtualBus2>
{strip(1,0,0,1,1,-3)}    <Strip index='1' ColorPanelx='0.000' ColorPanely='0.000' audibility_c='0.0' audibility_g='0.0' />
{strip(2,1,0,0,0,-60,1)}{strip(3,0,0,0,0,0)}{strip(4,1,1,1,0,-8.5)}{strip(5,1,0,1,0,-14)}    <StripComp index='1' gainin='0' attack='10' release='50' knee='0.5' comprate='3.0' threshold='-20' automakeup='0' gainout='2'/>
    <StripGate index='1' thresin='-45' damping='-60' attack='0' hold='500' release='1000'/>
    <Bus index='1' mute='0' dblevel='-4.00' EQon='1' />
    <Bus index='2' mute='1' dblevel='0.00' />
    <Bus index='4' mute='0' dblevel='0.00' />
    <Bus index='5' mute='0' dblevel='0.00' />
  </VoiceMeeterParameters>
  <VBAN status='1'><VBANStreamIn index='1' status='1'/></VBAN>
</VBAudioVoicemeeterSettings>
"""
open(os.path.join(app,'VoiceMeeterBananaDefault.xml'),'w',encoding='utf-8').write(vm)
def ch(name,dev,devname,mixes,apps=(),master=1,hw=False,fx=()):
    return dict(InputName=name,MixerIds=list(mixes),VolumeForMix=dict(mixes),MuteForMix={},DeviceSettings=dict(DeviceId=dev,DeviceName=devname,DeviceType='HardwareInputDevice' if hw else 'WaveSoftwareInputDevice'),AudioPluginConfigurations=[dict(Name=n,FilePath=p,BypassState=False) for n,p in fx],AudioAppConfigurations=[dict(ProcessName=a,DisplayName=a) for a in apps],MasterVolume=master,MasterMute=False,IsHiddenFromMixes=False)
wl=dict(General=dict(SortedInputList=['mic','sys','chat','game','music','web'],SortedMixList=['me','live','cm']),MixerConfiguration=dict(
 MixSettings=dict(me=dict(Name='Personal Mix',Volume=1,IsMuted=False,OutputDevices=[dict(Id='mock-headphones',Name='Headphones',FriendlyName='Headphones (USB Audio)')]),live=dict(Name='Stream Mix',Volume=1,IsMuted=False,OutputDevices=[]),cm=dict(Name='Chat Mix',Volume=1,IsMuted=False,OutputDevices=[])),
 InputSettings=dict(
  mic=ch("Elgato Wave:3",'mock-mic','Microphone (Elgato Wave:3)',{'live':1,'cm':1},hw=True,fx=[('Elgato EQ','C:\\VST3\\ElgatoEq.vst3'),('Elgato Noise Removal','C:\\VST3\\ElgatoNoiseRemoval.vst3')]),
  sys=ch('System','wl-system','System',{'me':.9,'live':.8}),
  chat=ch('Voice Chat','wl-chat','Voice Chat',{'me':.85},['Discord']),
  game=ch('Game','wl-game','Game',{'me':.8,'live':.9},['Cyberpunk2077']),
  music=ch('Music','wl-music','Music',{'me':.7,'live':.55},['Spotify'],.8),
  web=ch('Browser','wl-web','Browser',{'me':.9},['chrome','firefox'])),
 MainOutputDeviceSettings=dict(Id='mock-headphones',Name='Headphones'),DuckingSettings=dict(EnabledDuckingElements=['music']),ChannelBoostSettings={}))
open(os.path.join(loc,'Settings.json'),'w').write(json.dumps(wl))
