fn feed(game: &Game<'_>) {
    let mut slots = ::std::vec::Vec::with_capacity(41);
    for (i, s) in game.inventory.iter().enumerate() {
        if let Some(s) = s {
            if s.count > 0 && i < 36 {
                slots.push((i as u32, s.item.to_string(), s.count, s.damage));
            }
        }
    }
    for (i, s) in game.armor.iter().enumerate() {
        if let Some(s) = s {
            if s.count > 0 {
                slots.push(((39 - i) as u32, s.item.to_string(), s.count, s.damage));
            }
        }
    }
    if let Some(s) = &game.offhand {
        if s.count > 0 {
            slots.push((40, s.item.to_string(), s.count, s.damage));
        }
    }
    let mut mobs = ::std::vec::Vec::new();
    for m in (&game.mobs).into_iter() {
        mobs.push((m.id, m.health));
    }
    mod_mineagent::feed::publish(slots, game.selected as u32, mobs);
}
