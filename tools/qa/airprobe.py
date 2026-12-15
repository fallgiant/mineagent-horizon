"""Live: compare the mod's air/fluid readings with Horizon's while submerged at the drowning site."""
import time
from mq import *
ctl('respawn'); time.sleep(2)
ctl('command', 'gamemode survival @s'); ctl('command', 'tp @s -41.3 50 -4.5')
for i in range(10):
    time.sleep(1)
    st = state(); p = ctl('state').get('player', {})
    print(i, 'mod air', st.get('air'), 'inWater', st.get('inWater'), 'eyeInWater', st.get('eyeInWater'),
          '| horizon air', p.get('air'), 'y', round(p.get('position', [0, 0, 0])[1], 2), 'health', p.get('health'),
          '| survival', st.get('survival') or st.get('controllers', {}).get('survival') if isinstance(st.get('controllers'), dict) else st.get('survival'))
