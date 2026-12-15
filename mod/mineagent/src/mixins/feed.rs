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
        mobs.push((m.id, m.health, m.death_time > 0, m.extra.flag));
    }
    // Horizon's single tracked dragon has one health pool. Its eight
    // independently targetable parts use the consecutive IDs after the body.
    let dragon_id = game.dragon.as_ref().map(|d| d.id);
    if let Some(d) = game.dragon.as_ref() {
        if d.id != 0 && d.id <= u32::MAX - 8 {
            for id in d.id..=d.id + 8 {
                mobs.push((id, d.health, d.death_time > 0, false));
            }
        }
    }
    let breath = game.player.as_ref().map(|p| mod_mineagent::feed::Breath {
        air: p.air,
        gliding: p.fall_flying,
        eye_in_water: p.is_eye_in_fluid(horizon_client::motion::WATER),
        in_water: p.fluid_height(horizon_client::motion::WATER) > 0.0,
        fire_ticks: p.fire_ticks,
        in_lava: p.is_in_lava(),
        on_ground: p.ground.on_ground,
        velocity: [p.velocity.x, p.velocity.y, p.velocity.z],
        fall_distance: p.fall_distance,
    });
    let mut crystals = ::std::vec::Vec::new();
    for c in game.crystals.iter() {
        crystals.push((c.id, [c.position.x,c.position.y,c.position.z]));
    }
    let mut players = ::std::vec::Vec::new();
    for (id, name) in game.remote_player_names() {
        if let Some(uuid) = game.remote_player_uuid(id) {
            players.push((id, uuid, name));
        }
    }
    mod_mineagent::feed::publish(slots, game.selected as u32, mobs, breath, crystals, players, dragon_id);
}
