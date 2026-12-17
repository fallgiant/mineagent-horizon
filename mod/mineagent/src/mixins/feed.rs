fn feed(game: &Game<'_>) {
    // The existing tick lead runs once per unpaused game step, even when a
    // single rendered frame contains several steps. No capture outside QA.
    mod_mineagent::feed::course_sample(|| {
        if !game.integrated.as_ref().is_some_and(|server| server.world_name == "FleetLab")
            || game.dim.id() != "minecraft:overworld"
            || game.mode != horizon_client::command::args::GameMode::Survival
        {
            return None;
        }
        let p = game.player.as_ref()?;
        Some(mod_mineagent::feed::CourseFrame {
            tick: game.ticks,
            position: [p.position.x, p.position.y, p.position.z],
            velocity: [p.velocity.x, p.velocity.y, p.velocity.z],
            health: p.health.health(),
            grounded: p.ground.on_ground,
            effects: !game.potions.effects.list.is_empty(),
        })
    });
    let mut slots = ::std::vec::Vec::with_capacity(41);
    for (i, s) in game.inventory.iter().enumerate() {
        if let Some(s) = s {
            if s.count > 0 && i < 36 {
                let plain = s.extra.as_deref().is_none_or(|data| {
                    (s.item.ends_with("_pickaxe") || s.item.ends_with("_axe") || s.item.ends_with("_shovel") || s.item.ends_with("_hoe"))
                        && mod_mineagent::feed::plain_wear(
                            s.damage, data == &::std::default::Default::default(), data.wire.patch(),
                        )
                });
                slots.push((i as u32, s.item.to_string(), s.count, s.damage, plain));
            }
        }
    }
    for (i, s) in game.armor.iter().enumerate() {
        if let Some(s) = s {
            if s.count > 0 {
                slots.push(((39 - i) as u32, s.item.to_string(), s.count, s.damage, s.extra.is_none()));
            }
        }
    }
    if let Some(s) = &game.offhand {
        if s.count > 0 {
            slots.push((40, s.item.to_string(), s.count, s.damage, s.extra.is_none()));
        }
    }
    let mut mobs = ::std::vec::Vec::new();
    for m in (&game.mobs).into_iter() {
        mobs.push((m.id, m.health, m.death_time > 0, m.extra.flag, m.extra.using_item > 0));
    }
    // Horizon's single tracked dragon has one health pool. Its eight
    // independently targetable parts use the consecutive IDs after the body.
    let dragon_id = game.dragon.as_ref().map(|d| d.id);
    if let Some(d) = game.dragon.as_ref() {
        if d.id != 0 && d.id <= u32::MAX - 8 {
            for id in d.id..=d.id + 8 {
                mobs.push((id, d.health, d.death_time > 0, false, false));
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
    // On a connected client use only the last position sent by the server.
    // A local level without a network connection owns its eye positions.
    // Do not substitute client prediction when a remote has lost an id.
    let mut eyes = ::std::vec::Vec::new();
    for (id, local, velocity, _) in game.end.eyes_tracked() {
        let position = match game.remote.as_ref() {
            Some(remote) => match remote.tracked_entity(id as i32) {
                Some(("minecraft:eye_of_ender", position)) => position,
                _ => continue,
            },
            None => local,
        };
        eyes.push((id, position, velocity));
    }
    let mut players = ::std::vec::Vec::new();
    for (id, name) in game.remote_player_names() {
        if let Some(uuid) = game.remote_player_uuid(id) {
            players.push((id, uuid, name));
        }
    }
    // A nearby hull is not proof of boarding. Read the client passenger
    // relationship directly, including an observed empty seat after leaving.
    let frame = game.player.as_ref().map(|p| {
        let mut boats = ::std::vec::Vec::new();
        for b in game.boats.iter() {
            let dx = b.position.x - p.position.x;
            let dy = b.position.y - p.position.y;
            let dz = b.position.z - p.position.z;
            if dx * dx + dy * dy + dz * dz <= 48.0 * 48.0 || game.riding == Some(b.id) {
                boats.push(mod_mineagent::feed::Boat {
                    id: b.id,
                    // Remote servers can have unlisted passenger entities.
                    // Limit pickup to locally hosted worlds with fresh seat data.
                    empty: game.integrated.is_some() && game.riding != Some(b.id)
                        && b.listed_passengers.is_empty()
                        && game.seated_passengers(b.id).is_empty()
                        && game.ordered_passenger_slots(b.id).is_empty(),
                    kind: b.entity_type(),
                    position: [b.position.x, b.position.y, b.position.z],
                    velocity: [b.velocity.x, b.velocity.y, b.velocity.z],
                    yaw: b.yaw,
                });
            }
        }
        // Only the local End. The packet renderer draws cloud positions
        // and radii but does not expose particle type, so never infer the
        // dragon as owner. For a local simulation, exclude lingering potions
        // but retain both perched breath and fireball impact clouds.
        let mut clouds = ::std::vec::Vec::new();
        if game.integrated.is_some() && game.dim.id() == "minecraft:the_end" {
            let mut add = |id: u32, at: [f64; 3], radius: f32| {
                let dx = at[0] - p.position.x;
                let dy = at[1] - p.position.y;
                let dz = at[2] - p.position.z;
                if id > 0 && id <= i32::MAX as u32 && radius > 0.0 && radius <= 32.0
                    && dx * dx + dy * dy + dz * dz <= 48.0 * 48.0
                {
                    clouds.push((id, at, radius));
                }
            };
            if game.remote.is_some() {
                for c in &game.potions.clouds {
                    add(c.id, c.at, c.radius);
                }
            } else {
                for c in game.breath_clouds.iter() {
                    if c.potion.is_none() {
                        add(c.id, c.at, c.radius);
                    }
                }
            }
        }
        mod_mineagent::feed::PlayerFrame {
            dimension: game.dim.id().to_string(),
            sneaking: p.shift_key_down,
            hurt_time: p.health.hurt_animation_time.max(0) as u32,
            difficulty: game.ui.difficulty,
            absorption: p.health.absorption(),
            clouds,
            // The display clock may be overridden by local visual settings.
            // ClientHost's DragonRef is server-only. Read only the synced
            // phase of the tracked local dragon, never a destination.
            dragon_phase: if game.integrated.is_some() && dragon_id.is_some() && game.dim.id() == "minecraft:the_end" {
                game.dragon_status().get("dragon").and_then(|d| d.get("phase"))
                    .and_then(|p| p.as_u64()).and_then(|p| u8::try_from(p).ok())
            } else { None },
            integrated: game.integrated.is_some(),
            fleet_lab: game.integrated.as_ref().is_some_and(|server| server.world_name == "FleetLab"),
            day_time: game.world.day_time,
            can_sleep_now: game.bed_can_sleep_now(),
            sleeping_head: game.sleeping,
            mounted: game.riding,
            boats,
        }
    });
    mod_mineagent::feed::publish(slots, game.selected as u32, mobs, breath, crystals, players, dragon_id, eyes, frame);
}
