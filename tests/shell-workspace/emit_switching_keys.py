"""Record the actual replay's physical plan for the Rust driver/Seat fixture.

Only UI barriers/painting are replaced here. The fixture consumes these keys
through the production virtio ring/decode and production Seat/Registry. This
recorder is never used to qualify a guest or replace its native/pixel checks.
"""
from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import shell_switching


def key(code,down):print('K',code,int(down))
def tap(code):key(code,True);key(code,False)
def point(x,y):print('P',x,y)
class Recorded(shell_switching.Replay):
    def focus(self,label,view,anchor):print('F',view,label)
    def edit(self,label,view):
        if self.held:raise ValueError('shortcut still held before physical edit')
        print('E',view,label)


def record():
    # Native dispatch balance is checked by Rust against the real Seat queue;
    # this source recorder has no native serial stream to qualify.
    shell_switching.balanced=lambda *args,**kwargs:[]
    replay=Recorded({1:(3,77,[32,108,960,604]),3:(15,88,[68,128,820,544])},
        text=lambda:'',key=key,tap=tap,chord=None,point=point,
        wait=lambda *args:None,capture=lambda *args:None,admitted=None,changed=None)
    replay.run(1,3)
    if replay.held:raise ValueError('plan left physical keys down')
    print('R')
    replay.reopened(1,replay.views[3],4,(16,99,[68,128,820,544]))
    if replay.held:raise ValueError('reopened plan left physical keys down')


if __name__=='__main__':record()
