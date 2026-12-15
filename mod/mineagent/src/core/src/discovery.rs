//! Search the tools exposed by this particular instance. Ranking and aliases follow
//! the December 15 MineAgent adapter. No catalog is bundled into the native mod.
use crate::json::Json;

fn aliases(name: &str) -> &'static str {
    match name {
        "game.get_state" => "where location position coordinates snapshot state",
        "game.take_screenshot" => "screen screenshot picture vision",
        "world.get_player_locator" => "locate track player bearing",
        "baritone.follow" => "guard protect defend escort player companion hostile mobs",
        "baritone.cancel" => "stop mining navigation walking moving following pathing",
        "world.get_players" => "who online players connected",
        "world.get_nearby_entities" => "mobs creatures animals monsters entities",
        "inventory.summary" => "inventory check contents backpack totals items carrying",
        "inventory.get" => "slots container cursor",
        "baritone.goto" => "walk walking move moving navigate navigation coordinates path go",
        "baritone.get_status" => "builder stalled progress remaining blocks excavation status",
        "baritone.goto_block" => "nearest locate block",
        "baritone.mine" => "dig mining harvest ore wood logs diamonds",
        "food.gather" => "gather collect forage food",
        "furnace.smelt" => "cook smelting furnace private workers",
        "travel.aerial_start" => {
            "boat fly boatfly elytra elytrafly flight spear mace rocket free travel"
        }
        "travel.aerial_status" => "flight progress boat elytra landing correction",
        "travel.aerial_stop" => "flight cancel land boat elytra",
        "player.cancel_eat" => "stop eating",
        "player.eat" => {
            "eat eating food heal hunger health recover consume chicken apple nutrition"
        }
        "player.use_item_for" => "eat food drink hold use right click bow shield consume",
        "inventory.ensure_hotbar" => "select equip ready hotbar item hand",
        "crafting.craft" => "craft crafting make build recipe axe sword table tools",
        "crafting.list_recipes" => "craft recipe ingredients materials requirements",
        "agent.job_start" => "start run craft eat smelt job task",
        "agent.watch" => "wait watch health hunger inventory condition completion",
        "combat.get_status" => "combat status player duel pursuit",
        "world.inspect_movement" => "inspect movement blocked terrain tunnel",
        "world.scan_blocks" => "inspect blocks nearby scan terrain find ore diamonds",
        "baritone.clear_area" => {
            "clear area blocks completion tunnel excavate excavation chunk quarry bedrock"
        }
        "combat.get_consent" => "permission consent trusted duel pvp",
        _ => "",
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
}

fn normalize(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower
        .strip_prefix("mcp__mineagent__")
        .unwrap_or(&lower)
        .to_owned()
}

/// A real tool name wins over another tool's flattened alias. Only use aliases for
/// discovery. The caller must still require the canonical name for execution.
pub fn lookup<'a>(catalog: &'a [Json], name: &str) -> Option<&'a Json> {
    let key = normalize(name);
    let mut alias = None;
    for tool in catalog.iter().rev() {
        let Some(raw) = tool.s("name") else { continue };
        if raw.eq_ignore_ascii_case(&key) {
            return Some(tool);
        }
        if alias.is_none() && raw.replace('.', "_").eq_ignore_ascii_case(&key) {
            alias = Some(tool);
        }
    }
    alias
}

fn score(tool: &Json, name: &str, terms: &[&str], named: Option<&Json>, cancelling: bool) -> i32 {
    let name = name.to_lowercase();
    let action = name.rsplit('.').next().unwrap_or("");
    let description = tool.s("description").unwrap_or("").to_lowercase();
    let synonyms = aliases(&name);
    let mut score = if named.is_some_and(|t| std::ptr::eq(t, tool)) {
        1000
    } else {
        0
    };
    for &term in terms {
        if term == "get" && terms.len() > 1 {
            continue;
        }
        let part = words(&name).any(|p| p == term);
        let alias = synonyms.split_ascii_whitespace().any(|s| s == term);
        score += if action == term {
            14
        } else if part || alias {
            8
        } else if term.len() >= 3 && name.contains(term) {
            3
        } else if words(&description).any(|s| s == term) {
            2
        } else {
            0
        };
        if part && alias {
            score += 1
        }
    }
    if !cancelling
        && (matches!(action, "cancel" | "stop")
            || action.starts_with("cancel_")
            || action.starts_with("stop_")
            || action.ends_with("_stop"))
    {
        score = (score - 4).max(0);
    }
    if score != 0
        && action
            .strip_prefix("get_")
            .is_some_and(|a| terms.contains(&a))
    {
        score += 1;
    }
    score
}

fn valid(args: &Json) -> bool {
    let int = |key, min, max| match args.get(key) {
        None => true,
        Some(Json::Num(n)) => n.fract() == 0.0 && *n >= min && *n <= max,
        _ => false,
    };
    args.as_object().is_some()
        && ["name", "search"]
            .iter()
            .all(|k| matches!(args.get(k), None | Some(Json::Str(_))))
        && matches!(args.get("compact"), None | Some(Json::Bool(_)))
        && int("limit", 1.0, 16.0)
        && int("offset", 0.0, 9_007_199_254_740_991.0)
}

/// Implements the pinned adapter's agent.tools request. Always use the live, filtered
/// catalog so changing enabled tools takes effect without restarting the server.
pub fn discover(catalog: &[Json], args: &Json) -> Json {
    if !valid(args) {
        return Json::obj().with("error","invalid_arguments")
            .with("instruction","Use strings for search/name, integer limit 1–16, nonnegative integer offset and boolean compact.");
    }
    let exact = args.s("name").filter(|s| !s.is_empty());
    if let Some(tool) = exact.and_then(|key| lookup(catalog, key)) {
        return tool.clone();
    }
    let search = normalize(
        args.s("search")
            .filter(|s| !s.is_empty())
            .or(exact)
            .unwrap_or(""),
    );
    let named = lookup(catalog, &search);
    let mut terms = Vec::new();
    for term in words(&search) {
        if matches!(
            term,
            "the"
                | "a"
                | "an"
                | "to"
                | "and"
                | "for"
                | "with"
                | "how"
                | "do"
                | "i"
                | "am"
                | "my"
                | "is"
                | "can"
                | "please"
        ) || terms.contains(&term)
        {
            continue;
        }
        terms.push(term);
        if terms.len() == 32 {
            break;
        }
    }
    let cancelling = terms
        .iter()
        .any(|w| matches!(*w, "stop" | "cancel" | "abort" | "halt"));
    let mut ranked = Vec::new();
    for tool in catalog {
        let Some(name) = tool.s("name") else { continue };
        let weight = score(tool, name, &terms, named, cancelling);
        if terms.is_empty() || weight != 0 {
            ranked.push((weight, name, tool));
        }
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let offset = args.i("offset").unwrap_or(0) as usize;
    let limit = args
        .i("limit")
        .unwrap_or(if terms.is_empty() { 16 } else { 8 }) as usize;
    let compact = args.b("compact").unwrap_or(false);
    let mut selected = Vec::new();
    for &(_, name, tool) in ranked.iter().skip(offset).take(limit) {
        selected.push(if compact {
            Json::obj()
                .with("name", name)
                .with("description", tool.s("description").unwrap_or(""))
        } else {
            tool.clone()
        });
    }
    let next = offset.saturating_add(selected.len());
    let mut result = Json::obj()
        .with("tools", selected)
        .with("totalMatches", ranked.len());
    if let Some(name) = exact {
        result.set("error", "unknown_tool");
        result.set("requested", name);
    }
    if next < ranked.len() {
        result.set("nextOffset", next);
    }
    if ranked.is_empty() {
        result.set(
            "hint",
            "Try one action word such as eat, craft, mine or inventory.",
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog() -> Vec<Json> {
        [
            "baritone.cancel",
            "baritone.clear_area",
            "baritone.mine",
            "baritone.get_status",
            "furnace.smelt",
        ]
        .iter()
        .map(|name| {
            Json::obj()
                .with("name", *name)
                .with("description", "")
                .with("inputSchema", Json::obj())
        })
        .collect()
    }
    #[test]
    fn fleet_search() {
        let catalog = catalog();
        for (query, expected) in [
            ("dig", "baritone.mine"),
            ("stop mining", "baritone.cancel"),
            ("dig out a chunk to bedrock", "baritone.clear_area"),
            ("builder progress remaining blocks", "baritone.get_status"),
            ("private furnace", "furnace.smelt"),
        ] {
            let page = discover(&catalog, &Json::obj().with("search", query));
            assert_eq!(
                page.get("tools").unwrap().as_array().unwrap()[0].s("name"),
                Some(expected),
                "{query}"
            );
        }
    }
    #[test]
    fn exact_lookup_respects_enabled_catalog() {
        let mut catalog = catalog();
        let args = Json::obj()
            .with("name", " MCP__MineAgent__furnace_smelt ")
            .with("compact", true);
        assert_eq!(discover(&catalog, &args), catalog.pop().unwrap());
        assert_eq!(discover(&catalog, &args).s("error"), Some("unknown_tool"));
        catalog.push(Json::obj().with("name", "baritone_mine"));
        assert_eq!(lookup(&catalog, "baritone_mine"), catalog.last());
    }
    #[test]
    fn strict_options() {
        for args in [
            r#"{"limit":"2"}"#,
            r#"{"offset":-1}"#,
            r#"{"limit":2.5}"#,
            r#"{"limit":17}"#,
            r#"{"limit":0}"#,
            r#"{"offset":9007199254740992}"#,
            r#"{"compact":"true"}"#,
            r#"{"search":false}"#,
            r#"{"name":null}"#,
        ] {
            assert_eq!(
                discover(&catalog(), &Json::parse(args).unwrap()).s("error"),
                Some("invalid_arguments")
            );
        }
    }
}
