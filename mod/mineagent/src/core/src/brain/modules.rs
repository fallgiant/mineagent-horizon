//! Session-local, opt-in native policies behind MineAgent's Meteor RPCs.
//! Only idle controls are returned. There are no background tasks or target selectors.
use super::*;
use crate::snapshot::{Item, OFFHAND};

#[rustfmt::skip]
pub(super) const TOOLS: &[(&str,&str,&[&str],&[&str])] = &[
    ("meteor.list_modules","List Horizon's native idle modules. All start disabled in each session.",&["filter:string","activeOnly:boolean"],&[]),
    ("meteor.get_module","Inspect a native module and its current settings.",&["module:string"],&["module"]),
    ("meteor.set_module","Enable or disable a native session policy.",&["module:string","enabled:boolean"],&["module","enabled"]),
    ("meteor.set_setting","Set one session setting using its decimal or boolean string value.",&["module:string","setting:string","value:string"],&["module","setting","value"]),
    ("meteor.reset_setting","Restore the default value of a native module setting.",&["module:string","setting:string"],&["module","setting"]),
    ("meteor.disable_all","Disable all native session policies. Requires confirm=true.",&["confirm:boolean"],&["confirm"]),
];

#[derive(Clone, Copy)]
struct Setting {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    default: u8,
    // None denotes a boolean.
    range: Option<(u8, u8)>,
}

impl Setting {
    fn parse(self, value: &str) -> Option<u8> {
        match self.range {
            Some((lo, hi)) => value.parse::<u8>().ok().filter(|n| (lo..=hi).contains(n)),
            None => value.parse::<bool>().ok().map(u8::from),
        }
    }

    fn describe(self, value: u8) -> Json {
        let text = |n: u8| {
            if self.range.is_none() {
                (n != 0).to_string()
            } else {
                n.to_string()
            }
        };
        Json::obj()
            .with("name", self.name)
            .with("title", self.title)
            .with("group", "General")
            .with("description", self.description)
            .with("value", text(value))
            .with("default", text(self.default))
            .with("changed", value != self.default)
            .with("visible", true)
            .with("valueType", if self.range.is_some() { "Integer" } else { "Boolean" })
    }
}

struct Policy {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    settings: [Setting; 2],
}
const ARMOR: usize = 0;
const EAT: usize = 1;
const TOTEM: usize = 2;

#[rustfmt::skip]
const POLICIES:[Policy;3]=[
    Policy{name:"auto-armor", title:"Auto Armor",description:"Equip usable armor in empty slots and optionally upgrade unenchanted pieces.",settings:[
        Setting{name:"min-durability",title:"Min Durability",description:"Minimum remaining durability percentage (1-100).",default:5,range:Some((1,100))},
        Setting{name:"upgrade",title:"Upgrade",description:"Allow strictly stronger armor to replace plain armor. Preserve elytra and enchanted pieces.",default:0,range:None},
    ]},
    Policy{name:"auto-eat",title:"Auto Eat",description:"Eat safe carried food at low hunger. Avoid raw chicken and reserve golden apples by default.",settings:[
        Setting{name:"hunger",title:"Hunger",description:"Eat at or below this food level (0-19).",default:14,range:Some((0,19))},
        Setting{name:"golden-apples",title:"Golden Apples",description:"Permit golden apples as a last resort. Enchanted golden apples are always reserved.",default:0,range:None},
    ]},
    Policy{name:"auto-totem",title:"Auto Totem",description:"Equip a carried totem of undying in the offhand at low health.",settings:[
        Setting{name:"health",title:"Health",description:"Health including absorption at or below which to equip a totem (1-40).",default:10,range:Some((1,40))},
        Setting{name:"replace-offhand",title:"Replace Offhand",description:"Swap the previous offhand stack back into the totem's inventory slot.",default:1,range:None},
    ]},
];

#[derive(Default)]
pub(super) struct Modules {
    active: [bool; 3],
    overrides: [[Option<u8>; 2]; 3],
    next_click: u64,
    retry_food: u64,
    meal: Option<Meal>,
}

struct Meal {
    slot: u8,
    item: String,
    before: u32,
    original: u8,
    since: u64,
}

fn matches_name(query: &str, name: &str, title: &str) -> bool {
    query.eq_ignore_ascii_case(name) || query.eq_ignore_ascii_case(title)
}

impl Modules {
    fn value(&self, module: usize, setting: usize) -> u8 {
        self.overrides[module][setting].unwrap_or(POLICIES[module].settings[setting].default)
    }
    fn describe(&self, i: usize, details: bool) -> Json {
        let p = &POLICIES[i];
        let mut out = Json::obj()
            .with("name", p.name)
            .with("title", p.title)
            .with("description", p.description)
            .with("active", self.active[i])
            .with("category", if i == EAT { "Player" } else { "Combat" })
            .with("favorite", false)
            .with("settingsCount", p.settings.len())
            .with("info", "Horizon native, idle only, session settings");
        if details {
            out.set(
                "settings",
                p.settings
                    .iter()
                    .enumerate()
                    .map(|(j, s)| s.describe(self.value(i, j)))
                    .collect::<Vec<_>>(),
            );
        }
        out
    }

    fn tool(&mut self, tool: &str, a: &Json) -> Json {
        if tool == "meteor.list_modules" {
            if a.get("activeOnly").is_some() && a.b("activeOnly").is_none()
                || a.get("filter").is_some() && a.s("filter").is_none()
            {
                return err("invalid_arguments", "Expected a string filter and boolean activeOnly");
            }
            let filter = a.s("filter").unwrap_or("").trim().to_ascii_lowercase();
            let active = a.b("activeOnly").unwrap_or(false);
            let modules = POLICIES
                .iter()
                .enumerate()
                .filter(|(i, p)| {
                    (!active || self.active[*i])
                        && (p.name.contains(&filter)
                            || p.description.to_ascii_lowercase().contains(&filter)
                            || p.title.to_ascii_lowercase().contains(&filter))
                })
                .map(|(i, _)| self.describe(i, false))
                .collect::<Vec<_>>();
            return Json::obj().with("count", modules.len()).with("modules", modules);
        }
        if tool == "meteor.disable_all" {
            if a.b("confirm") != Some(true) {
                return err("confirmation_required", "Set confirm=true to disable all modules");
            }
            let n = self.active.iter().filter(|&&on| on).count();
            self.active.fill(false);
            self.meal = None;
            return Json::obj().with("disabled", n);
        }
        let Some(name) = a.s("module") else {
            return err("invalid_arguments", "Expected a module name");
        };
        let Some(i) = POLICIES.iter().position(|p| matches_name(name, p.name, p.title)) else {
            return err("module_not_found", "Unknown native module");
        };
        match tool {
            "meteor.get_module" => self.describe(i, true),
            "meteor.set_module" => {
                let Some(on) = a.b("enabled") else {
                    return err("invalid_arguments", "Expected boolean enabled");
                };
                self.active[i] = on;
                if i == EAT && !on {
                    self.meal = None;
                }
                self.describe(i, false)
            }
            "meteor.set_setting" | "meteor.reset_setting" => {
                let Some(key) = a.s("setting") else {
                    return err("invalid_arguments", "Expected a setting name");
                };
                let Some(j) = POLICIES[i]
                    .settings
                    .iter()
                    .position(|s| matches_name(key, s.name, s.title))
                else {
                    return err("setting_not_found", "Unknown setting for this module");
                };
                let setting = POLICIES[i].settings[j];
                self.overrides[i][j] = if tool == "meteor.reset_setting" {
                    None
                } else {
                    let Some(value) = a.s("value").and_then(|x| setting.parse(x)) else {
                        return err("invalid_setting_value", setting.description);
                    };
                    Some(value)
                };
                if i == EAT {
                    self.meal = None;
                }
                setting.describe(self.value(i, j))
            }
            _ => unreachable!(),
        }
    }

    fn move_item(&mut self, s: &Snapshot, op: InvOp) -> Controls {
        // Let the adapter finish opening the inventory, clicking and closing it.
        self.next_click = s.tick.saturating_add(8);
        Controls {
            inventory: vec![op],
            active: true,
            ..Controls::idle()
        }
    }

    fn armor(&self, s: &Snapshot) -> Option<InvOp> {
        let minimum = self.value(ARMOR, 0) as u64;
        let upgrade = self.value(ARMOR, 1) != 0;
        let mut best = None;
        for i in 0..36 {
            let Some(item) = s.item(i) else { continue };
            let Some(target) = inventory::armor_slot(&item.id) else {
                continue;
            };
            let points = inventory::armor_points(&item.id);
            if points == 0
                || item.count != 1
                || item.enchant("binding_curse") > 0
                || item
                    .durability_left()
                    .is_none_or(|left| u64::from(left) * 100 < minimum * u64::from(item.max_damage))
            {
                continue;
            }
            let worn = s.item(target);
            if worn.is_some_and(|old| {
                !upgrade || inventory::armor_slot(&old.id) != Some(target) || !old.enchantments.is_empty()
            }) {
                continue;
            }
            let prev = worn.map_or(0, |it| inventory::armor_points(&it.id));
            if points <= prev {
                continue;
            }
            let op = if worn.is_none() {
                InvOp::QuickMove { index: i }
            } else if i < 9 {
                InvOp::Swap {
                    index: target,
                    hotbar: i as u8,
                }
            } else if let Some(empty) = (0..9).find(|&h| s.item(h).is_none()) {
                // Re-evaluate after staging. Never take off the current piece first.
                InvOp::Swap {
                    index: i,
                    hotbar: empty as u8,
                }
            } else {
                continue;
            };
            let score = (
                points - prev,
                item.enchant("protection"),
                item.durability_left().unwrap_or(0),
            );
            if best.as_ref().is_none_or(|(previous, _)| score > *previous) {
                best = Some((score, op));
            }
        }
        best.map(|(_, op)| op)
    }

    fn food(&self, item: &Item) -> Option<(bool, u32, u32)> {
        if item.count == 0 || matches!(item.short(), "chicken" | "enchanted_golden_apple") {
            return None;
        }
        let ordinary = item.short() != "golden_apple";
        if !ordinary && self.value(EAT, 1) == 0 {
            return None;
        }
        inventory::food_value(&item.id).map(|(n, sat)| (ordinary, n, (sat * 10.) as u32))
    }

    fn eat(&mut self, s: &Snapshot) -> Option<Controls> {
        if let Some(meal) = self.meal.take() {
            let elapsed = s.tick.saturating_sub(meal.since);
            if s.food > meal.before || elapsed > 60 {
                self.retry_food = s.tick.saturating_add(if elapsed > 60 { 100 } else { 5 });
                return Some(Controls {
                    active: true,
                    select: (s.selected == meal.slot).then_some(meal.original),
                    ..Controls::idle()
                });
            }
            if s.selected != meal.slot || s.held().is_none_or(|it| it.id != meal.item || it.count == 0) {
                return None;
            }
            self.meal = Some(meal);
            // Never press use into a block or entity. Look away first, and
            // time out under a low ceiling rather than interacting with it.
            return Some(if s.crosshair.is_some() {
                Controls {
                    active: true,
                    pitch: Some(-80.),
                    ..Controls::idle()
                }
            } else {
                Controls {
                    active: true,
                    use_hold: true,
                    ..Controls::idle()
                }
            });
        }
        if s.food > self.value(EAT, 0) as u32 || s.tick < self.retry_food || s.using_item {
            return None;
        }
        let (slot, item, _) = (0..36)
            .filter_map(|i| {
                let item = s.item(i)?;
                Some((i, item, self.food(item)?))
            })
            .max_by_key(|(i, _, score)| (*score, *i == s.selected as usize, *i < 9))?;
        if slot >= 9 {
            let hotbar = (0..9)
                .find(|&i| s.item(i).is_none())
                .unwrap_or_else(|| (s.selected as usize + 1) % 9);
            return Some(self.move_item(
                s,
                InvOp::Swap {
                    index: slot,
                    hotbar: hotbar as u8,
                },
            ));
        }
        self.meal = Some(Meal {
            slot: slot as u8,
            item: item.id.clone(),
            before: s.food,
            original: s.selected,
            since: s.tick,
        });
        Some(Controls {
            active: true,
            select: Some(slot as u8),
            ..Controls::idle()
        })
    }
}

impl Brain {
    pub(super) fn module_tool(&mut self, tool: &str, a: &Json) -> Option<Json> {
        if !tool.starts_with("meteor.") || !TOOLS.iter().any(|entry| entry.0 == tool) {
            return None;
        }
        Some(self.modules.tool(tool, a))
    }

    pub(super) fn module_tick(&mut self, s: &Snapshot, _w: &dyn BlockView) -> Option<Controls> {
        if !self.modules.active.contains(&true) {
            return None;
        }
        if self.loop_stopped
            || !s.in_world
            || s.dead
            || s.creative
            || s.health <= 0.
            || s.screen_open
            || s.menu.is_some()
            || s.gliding
            || s.selected > 8
            || s.inventory.len() <= OFFHAND
            || !self.pending_inventory.is_empty()
            || self.pending_select.is_some()
            || self.pending_look.is_some()
            || self.extra.busy()
            || self.eating.is_some()
            || s.blocking
            || (s.using_item && self.modules.meal.is_none())
        {
            self.modules.meal = None;
            return None;
        }
        let m = &mut self.modules;
        if s.tick < m.next_click {
            return None;
        }
        if m.active[TOTEM]
            && s.health + s.absorption <= m.value(TOTEM, 0) as f32
            && s.offhand()
                .is_none_or(|it| it.short() != "totem_of_undying" && m.value(TOTEM, 1) != 0)
            && let Some(index) = (0..36).find(|&i| {
                s.item(i)
                    .is_some_and(|it| it.short() == "totem_of_undying" && it.count == 1)
            })
        {
            m.meal = None;
            return Some(m.move_item(
                s,
                InvOp::Swap {
                    index,
                    hotbar: OFFHAND as u8,
                },
            ));
        }
        if m.active[EAT]
            && let Some(c) = m.eat(s)
        {
            return Some(c);
        }
        if m.active[ARMOR]
            && !s.using_item
            && let Some(op) = m.armor(s)
        {
            return Some(m.move_item(s, op));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Crosshair;

    fn setup() -> (Brain, Sim) {
        (
            Brain::new("native", "session".into()),
            Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)),
        )
    }

    fn enable(b: &mut Brain, name: &str) {
        let reply = b
            .module_tool(
                "meteor.set_module",
                &Json::obj().with("module", name).with("enabled", true),
            )
            .unwrap();
        assert_eq!(reply.b("active"), Some(true));
    }

    fn set(b: &mut Brain, name: &str, key: &str, value: &str) -> Json {
        b.module_tool(
            "meteor.set_setting",
            &Json::obj()
                .with("module", name)
                .with("setting", key)
                .with("value", value),
        )
        .unwrap()
    }
    fn step(b: &mut Brain, sim: &mut Sim) -> Controls {
        let action = b.module_tick(&sim.snapshot(), &sim.world).unwrap();
        sim.apply(&action);
        action
    }

    #[test]
    fn discovery_is_limited_idempotent_and_filterable() {
        let (mut b, _) = setup();
        assert_eq!(TOOLS.len(), 6);
        assert!(b.module_tool("meteor.other", &Json::obj()).is_none());
        assert_eq!(
            b.module_tool("meteor.list_modules", &Json::obj()).unwrap().i("count"),
            Some(3)
        );
        let filter = Json::obj().with("activeOnly", true).with("filter", "HuNgEr");
        assert_eq!(
            b.module_tool("meteor.list_modules", &filter).unwrap().i("count"),
            Some(0)
        );
        enable(&mut b, "Auto Eat");
        enable(&mut b, "auto-eat");
        assert_eq!(
            b.module_tool("meteor.list_modules", &filter).unwrap().i("count"),
            Some(1)
        );
        let args = Json::obj().with("module", "Auto Eat");
        let details = b.module_tool("meteor.get_module", &args).unwrap();
        assert_eq!(details.get("settings").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(
            b.module_tool("meteor.set_module", &args).unwrap().s("error"),
            Some("invalid_arguments")
        );
        assert_eq!(
            b.module_tool(
                "meteor.set_module",
                &Json::obj().with("module", "kill-aura").with("enabled", true)
            )
            .unwrap()
            .s("error"),
            Some("module_not_found")
        );
    }

    #[test]
    fn settings_are_typed_scoped_and_resettable() {
        let (mut b, _) = setup();
        assert_eq!(set(&mut b, "auto-eat", "HUNGER", "18").b("changed"), Some(true));
        for n in ["20", "-1", "all", "1.2"] {
            assert_eq!(
                set(&mut b, "auto-eat", "Hunger", n).s("error"),
                Some("invalid_setting_value")
            );
        }
        assert_eq!(b.modules.value(EAT, 0), 18);
        assert_eq!(
            set(&mut b, "auto-armor", "hunger", "4").s("error"),
            Some("setting_not_found")
        );
        assert_eq!(
            set(&mut b, "auto-armor", "upgrade", "yes").s("error"),
            Some("invalid_setting_value")
        );
        let args = Json::obj().with("module", "Auto Eat").with("setting", "hunger");
        let reset = b.module_tool("meteor.reset_setting", &args).unwrap();
        assert_eq!(reset.s("value"), Some("14"));
        assert_eq!(reset.b("changed"), Some(false));
    }

    #[test]
    fn idle_only_and_disable_all_requires_confirmation() {
        let (mut b, mut sim) = setup();
        sim.give(8, "diamond_boots", 1);
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        for policy in POLICIES {
            enable(&mut b, policy.name);
        }
        let s = sim.snapshot();
        for blocked in [
            Snapshot {
                dead: true,
                ..s.clone()
            },
            Snapshot {
                creative: true,
                ..s.clone()
            },
            Snapshot {
                screen_open: true,
                ..s.clone()
            },
            Snapshot {
                in_world: false,
                ..s.clone()
            },
            Snapshot {
                using_item: true,
                ..s.clone()
            },
            Snapshot {
                gliding: true,
                ..s.clone()
            },
        ] {
            assert!(b.module_tick(&blocked, &sim.world).is_none());
        }
        b.loop_stopped = true;
        assert!(b.module_tick(&s, &sim.world).is_none());
        b.loop_stopped = false;
        assert_eq!(
            b.module_tool("meteor.disable_all", &Json::obj()).unwrap().s("error"),
            Some("confirmation_required")
        );
        assert!(b.module_tick(&s, &sim.world).is_some());
        assert_eq!(
            b.module_tool("meteor.disable_all", &Json::obj().with("confirm", true))
                .unwrap()
                .i("disabled"),
            Some(3)
        );
        assert!(b.module_tick(&Snapshot { tick: 20, ..s }, &sim.world).is_none());
    }

    #[test]
    fn low_health_totem_respects_absorption_and_offhand_and_preempts_armor() {
        let (mut b, mut sim) = setup();
        sim.give(9, "totem_of_undying", 1);
        sim.give(40, "shield", 1);
        sim.give(8, "iron_boots", 1);
        enable(&mut b, "auto-totem");
        sim.health = 9.;
        let boosted = Snapshot {
            absorption: 2.,
            ..sim.snapshot()
        };
        assert!(b.module_tick(&boosted, &sim.world).is_none());
        set(&mut b, "auto-totem", "Replace Offhand", "false");
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        set(&mut b, "auto-totem", "replace-offhand", "true");
        enable(&mut b, "auto-armor");
        step(&mut b, &mut sim);
        assert_eq!(sim.snapshot().offhand().unwrap().short(), "totem_of_undying");
        assert_eq!(sim.snapshot().item(9).unwrap().short(), "shield");
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        sim.tick += 10;
        step(&mut b, &mut sim);
        assert_eq!(sim.snapshot().item(36).unwrap().short(), "iron_boots");
    }

    #[test]
    fn armor_avoids_binding_damage_and_flight_equipment() {
        let (mut b, mut sim) = setup();
        enable(&mut b, "auto-armor");
        set(&mut b, "auto-armor", "upgrade", "true");
        sim.give(38, "elytra", 1);
        sim.give(1, "diamond_chestplate", 1);
        sim.give(2, "netherite_helmet", 1);
        sim.inventory[2]
            .as_mut()
            .unwrap()
            .enchantments
            .push(("minecraft:binding_curse".into(), 1));
        sim.give(3, "diamond_helmet", 1);
        let item = sim.inventory[3].as_mut().unwrap();
        item.damage = item.max_damage - 1;
        sim.give(10, "iron_helmet", 1);
        step(&mut b, &mut sim);
        assert_eq!(sim.snapshot().item(39).unwrap().short(), "iron_helmet");
        sim.tick += 10;
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        assert_eq!(sim.snapshot().item(38).unwrap().short(), "elytra");
    }

    #[test]
    fn upgrade_is_opt_in_and_stages_without_unequipping() {
        let (mut b, mut sim) = setup();
        enable(&mut b, "auto-armor");
        sim.give(37, "iron_leggings", 1);
        sim.give(14, "diamond_leggings", 1);
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        set(&mut b, "auto-armor", "upgrade", "true");
        step(&mut b, &mut sim);
        assert_eq!(sim.snapshot().item(37).unwrap().short(), "iron_leggings");
        sim.tick += 10;
        step(&mut b, &mut sim);
        assert_eq!(sim.snapshot().item(37).unwrap().short(), "diamond_leggings");
        assert_eq!(sim.snapshot().item(0).unwrap().short(), "iron_leggings");
    }

    #[test]
    fn eat_from_storage_after_confirmed_selection_and_restore_previous_slot() {
        let (mut b, mut sim) = setup();
        sim.food = 15;
        sim.selected = 4;
        sim.give(18, "bread", 3);
        enable(&mut b, "auto-eat");
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        set(&mut b, "auto-eat", "hunger", "15");
        step(&mut b, &mut sim);
        sim.tick += 10;
        assert!(!step(&mut b, &mut sim).use_hold);
        assert_eq!(sim.snapshot().held().unwrap().short(), "bread");
        let blocked = Snapshot {
            crosshair: Some(Crosshair::Entity { id: 22 }),
            ..sim.snapshot()
        };
        let away = b.module_tick(&blocked, &sim.world).unwrap();
        assert!(!away.use_hold && !away.attack_click && !away.use_click);
        assert!(step(&mut b, &mut sim).use_hold);
        sim.food = 20;
        assert!(!step(&mut b, &mut sim).use_hold);
        assert_eq!(sim.selected, 4);
    }

    #[test]
    fn reserve_rare_items_and_never_use_a_replaced_food_stack() {
        let (mut b, mut sim) = setup();
        enable(&mut b, "auto-eat");
        sim.food = 1;
        for (i, id) in ["chicken", "enchanted_golden_apple", "golden_apple", "pufferfish"]
            .iter()
            .enumerate()
        {
            sim.give(i, id, 1);
        }
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
        set(&mut b, "auto-eat", "golden-apples", "true");
        step(&mut b, &mut sim);
        assert_eq!(sim.selected, 2);
        sim.give(2, "water_bucket", 1);
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn disabling_mid_meal_releases_use_immediately() {
        let (mut b, mut sim) = setup();
        enable(&mut b, "auto-eat");
        sim.food = 4;
        sim.give(1, "bread", 1);
        step(&mut b, &mut sim);
        assert!(step(&mut b, &mut sim).use_hold);
        b.module_tool(
            "meteor.set_module",
            &Json::obj().with("module", "auto-eat").with("enabled", false),
        );
        assert!(b.module_tick(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn public_rpc_controls_idle_ticks_and_honors_global_stop() {
        let (mut b, mut sim) = setup();
        sim.give(10, "iron_helmet", 1);
        sim.give(11, "iron_boots", 1);
        let toggle = Json::obj().with("module", "auto-armor").with("enabled", true);
        let result = b.call("meteor.set_module", &toggle, &sim.snapshot(), &sim.world);
        assert_eq!(result.b("active"), Some(true));
        let equip = b.tick(&sim.snapshot(), &sim.world);
        assert_eq!(equip.inventory.len(), 1);
        sim.apply(&equip);
        sim.tick += 12;
        b.call("agent.stop", &Json::obj(), &sim.snapshot(), &sim.world);
        assert!(b.tick(&sim.snapshot(), &sim.world).inventory.is_empty());
        b.call("agent.resume_loop", &Json::obj(), &sim.snapshot(), &sim.world);
        assert_eq!(b.tick(&sim.snapshot(), &sim.world).inventory.len(), 1);
    }
}
