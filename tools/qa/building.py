"""Disposable FleetLab builder checks. Run building.py --list for case names."""
import field
from field import X, Y, Z, call, check, cmd, expect, guard, inventory, player, supply, ticks, until, xyz


def cell(x, y=0, block="cobblestone", **options):
    return dict(x=X+x, y=Y+y, z=Z, block=block, **options)


def build(log, cells, reject=False):
    guard()
    ticks()
    start = call("baritone.build", cells=cells, timeoutSeconds=35)
    log.setdefault("starts", []).append(start)
    if reject:
        check(start.get("error") and not start.get("started"), start)
        return
    check(start.get("started"), start)
    result = until("builder", lambda: call("baritone.get_status").get("builder"),
                   lambda r: r and r.get("finished"), 40)
    log.setdefault("results", []).append(result)
    ticks()
    guard()
    return result


def repair(log):
    # The cantilever has no floor. Only the new upper block can support it.
    cmd(f"setblock {xyz((X+6, Y, Z))} dirt")
    cmd(f"setblock {xyz((X+7, Y, Z))} cobblestone")
    supply(cobblestone=3)
    cells = [cell(5, 1), cell(6, 1), cell(6, replace="dirt"), cell(7)]
    result = build(log, cells)
    check(result["completed"] and all(c["verified"] for c in result["cells"]), result)
    check(sum(c["placementConfirmed"] for c in result["cells"]) == 3, result)
    check(sum(c["breakConfirmed"] for c in result["cells"]) == 1, result)
    check(player()["block_pos"] != [X, Y, Z], player())
    for c in cells:
        expect((c["x"], c["y"], c["z"]), c["block"])
    expect((X+5, Y, Z), "air")
    again = build(log, cells)
    check(again["completed"] and not any(c["placementConfirmed"] for c in again["cells"]), again)


def shortage(log):
    cmd(f"setblock {xyz((X+2, Y, Z))} dirt")
    supply(cobblestone=1)
    result = build(log, [cell(2, replace="dirt"), cell(3)])
    check(result["reason"] == "missing_materials", result)
    check(result["materials"]["minecraft:cobblestone"]["missing"] == 1, result)
    expect((X+2, Y, Z), "dirt")
    expect((X+3, Y, Z), "air")
    inventory({"cobblestone": 1})


def occupied(log):
    cmd(f"setblock {xyz((X+3, Y, Z))} chest")
    supply(cobblestone=2)
    build(log, [cell(2), cell(3, replace="dirt")], reject=True)
    expect((X+2, Y, Z), "air")
    expect((X+3, Y, Z), "chest")
    inventory({"cobblestone": 2})


def unsupported(log):
    supply(cobblestone=1)
    result = build(log, [cell(2, 2)])
    check(result["reason"] == "no_support", result)
    expect((X+2, Y+2, Z), "air")
    inventory({"cobblestone": 1})


if __name__ == "__main__":
    field.CASES = {fn.__name__: fn for fn in (repair, shortage, occupied, unsupported)}
    raise SystemExit(field.main())
