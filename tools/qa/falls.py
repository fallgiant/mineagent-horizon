import sys
from scenarios import *
for h in map(int, sys.argv[1:]):
    arena(); cmd('effect clear @s')
    for item in ('iron_helmet', 'iron_chestplate', 'iron_leggings', 'iron_boots'):
        cmd(f'item replace entity @s armor.{ {"iron_helmet":"head","iron_chestplate":"chest","iron_leggings":"legs","iron_boots":"feet"}[item] } with minecraft:air')
    if have('water_bucket') == 0:
        give('water_bucket')
    time.sleep(0.5)
    tp(X, Y + h, Z)
    time.sleep(h / 10 + 2.5)
    ad = call('mineagent.bridge_status')['adapter']
    print('fall', h, 'hp', hp(), 'clickYs(above ground)', [round(y - Y, 2) for y in eval(ad['clickYs'].replace('[', '[').replace(']', ']'))][-3:], flush=True)
