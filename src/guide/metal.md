# Struck metal and experimental textures

Print one plucked note, then reuse the stem for a layered strike, a drone and a backwards sweep.

Slowing a single note preserves its frequency ratios. For the strike, stack copies at non-integer ratios with different decay times. The high components should die away first. For the drone, skip the attack and prolong a narrow slice. For a mechanical rise, reverse the attack and bend the pitch. These are experiments, not a physical model. Listen for the shape of the decay as well as the brightness.

This complete example uses Python only to pass JSON between PHYZOME commands. Run in an empty directory. The source is a concert A with no room effect. In each new score, add the listed clips to one track using both hashes from its import. All times except note positions and lengths are in seconds.

```sh
python3 - <<'PY'
import json, subprocess
def run(*args):
    argv = [a if isinstance(a,str) else json.dumps(a) for a in args]
    return json.loads(subprocess.check_output(["phyzome",*argv]))
def new(name,voice):
    run("new",name+".json",dict(title=name,bpm=120,beats=16,
        layers=[dict(id="part",voice=voice,space=0,tone=0.75 if voice=="pluck" else 0.5)]))
new("strike","pluck")
run("edit","strike.json",dict(op="insert",layer="part",
    note=dict(beat=0,len=2,key=69,vel=105)))
run("render","strike.json","printed")
def make(name,seconds,clips):
    new(name,"audio")
    f=name+".json"
    a=run("audio","import",f,"printed/stems/part.wav")
    edits=[]
    for spec in clips:
        c=dict(start=0,source=a["source"],converted=a["converted"],**spec)
        edits.append(dict(op="clip",layer="part",change=dict(action="add",clip=c)))
    run("edit",f,edits)
    run("deliver",f,name+".wav",dict(seconds=seconds,fade_seconds=0.05))
    print(name,run("audio","probe",name+".wav")["peak_dbfs"])
make("metal",6,[dict(to=0.6,stretch=t,pitch=p,gain=g)
    for t,p,g in [(10,0,0.8),(7,5.7,0.65),(4,13.2,0.55)]])
make("drone",8,[{"from":0.025,"to":0.525,"stretch":16,
    "pitch":-12,"fade_in":0.2,"fade_out":0.5}])
make("rise",3,[dict(to=0.75,reverse=True,stretch=4,
    pitch_curve=[dict(at=0,value=-9),dict(at=1,value=7)])])
PY
```

In a test print, peaks near 440, 612 and 943 Hz dropped by about 7, 10 and 17 dB respectively between early and late windows. Those ratios and uneven decays are useful checks, not a listening judgement. The drone lasted eight seconds. The reversed sweep grew louder toward its end. Compare the strike to the printed part. For grain and pitch limits see `phyzome guide stretch`.
