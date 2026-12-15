// Produce a deterministic trace using the actual MineAgent classes in the pinned JAR.
import dev.mineagent.control.BuilderRecovery;
import dev.mineagent.control.ClearanceEvidence;
import dev.mineagent.control.ExcavationPlan;
import java.util.BitSet;
import java.util.Random;

public final class FleetOracle {
    static final Random rng = new Random(20261215);
    static final int[] intervals = {0, 1, 1999, 2000, 2999, 3000, 4999, 5000, 9999, 10000, 30000, 30001};
    static long advance(long now) {
        return now + intervals[rng.nextInt(intervals.length)];
    }

    static void scan(int layer) {
        var plan = new ExcavationPlan(layer);
        var area = new BitSet();
        area.set(0, layer * 150);
        System.out.println("plan " + layer);
        long ms = 0;
        for (int step = 0; step < 120; step++) {
            int start = 0, end = 0;
            boolean fill = false;
            if (step > 0) {
                switch (rng.nextInt(6)) {
                    case 0 -> { start = plan.first(); end = plan.last() + 1; }
                    case 1 -> { start = rng.nextInt(layer * 150); end = start + 1; fill = true; }
                    case 2 -> { start = area.length() - 1; end = start + 1; }
                    case 3 -> { start = Math.max(0,area.length() - rng.nextInt(2 * layer)); end = area.length(); }
                }
                area.set(start, end, fill);
                ms = advance(ms);
            }
            boolean running = rng.nextBoolean(), blocked = rng.nextInt(9) == 0;
            var action = plan.scan(area, ms * 1_000_000, running, blocked);
            System.out.println("scan " + start + " " + end + " " + fill + " " + ms + " " + running
                    + " " + blocked + " " + action + " " + plan.first() + " " + plan.last() + " " + plan.replans());
            if (action == ExcavationPlan.Action.COMPLETE || action == ExcavationPlan.Action.STALLED) break;
        }
    }

    static void recovery() {
        var guard = new BuilderRecovery();
        var evidence = new ClearanceEvidence();
        int confirmed = 0;
        long ms = 0;
        for (int i = 0; i < 6000; i++) {
            ms = advance(ms);
            int cell = rng.nextInt(64);
            int x = rng.nextInt(5);
            String op = switch (rng.nextInt(14)) {
                case 0 -> "reset";
                case 1, 2 -> "blocked";
                case 3, 4, 5 -> "detour";
                case 6 -> "require";
                case 7, 8 -> "air";
                case 9 -> "solid";
                default -> "water";
            };
            boolean result = false;
            long ns = ms * 1_000_000;
            switch (op) {
                case "reset" -> { guard.reset(); evidence.reset(); }
                case "blocked" -> guard.blocked(ns, confirmed);
                case "detour" -> result = guard.tryDetour(ns);
                case "require" -> evidence.require(cell);
                case "air", "solid" -> {
                    result = evidence.observe(cell, op.equals("air"));
                    if (result) confirmed++;
                }
                case "water" -> result = guard.waterLoop(ns, confirmed, x, 62.5, 1562.5);
            }
            var pending = new BitSet();
            evidence.includePending(pending);
            System.out.println(op + " " + ms + " " + cell + " " + x + " " + result + " " + guard.pending()
                    + " " + guard.attempts() + " " + guard.breakConfirmed(confirmed) + " " + evidence.complete()
                    + " " + evidence.cleared(cell, true) + " " + pending.cardinality());
        }
    }
    public static void main(String[] args) {
        for (int i = 0; i < 100; i++) {
            for (int layer : new int[]{1, 4, 64, 256}) scan(layer);
        }
        recovery();
    }
}
