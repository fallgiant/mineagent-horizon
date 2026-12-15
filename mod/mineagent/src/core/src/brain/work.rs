use super::*;
use crate::workshop::Workshop;
impl Brain {
    pub(super) fn start_work(
        &mut self,
        tool: &str,
        args: &Json,
        id: &str,
        s: &Snapshot,
        world: &dyn BlockView,
    ) -> Json {
        let job = match self.jobs.start(s.millis, tool, id, args.clone()) {
            Err((code, message)) => return err(&code, message),
            Ok((job, false)) => return job.to_json(false).with("duplicate", true),
            Ok((job, true)) => job,
        };
        let result = if tool == "player.eat" {
            let response = self.call_inner(tool, args, s, world);
            if response.get("eating").is_some() {
                self.eat_job = Some(job.id.clone());
                Ok(())
            } else {
                Err((
                    "cannot_eat".into(),
                    response
                        .s("reason")
                        .or(response.s("message"))
                        .unwrap_or("Cannot eat now")
                        .into(),
                ))
            }
        } else {
            self.workshop.start(&job.id, tool, args, s, world)
        };
        if let Err((code, msg)) = result {
            let r = err(&code, msg);
            self.finish_work(&job.id, false, r.clone());
            return r.with("id", job.id);
        }
        self.event(
            "job_started",
            Json::obj().with("id", job.id.as_str()).with("tool", tool),
        );
        job.to_json(false)
    }
    pub(super) fn finish_work(&mut self, id: &str, ok: bool, result: Json) {
        self.jobs.finish(
            id,
            if ok {
                JobState::Completed
            } else {
                JobState::Failed
            },
            result.clone(),
        );
        self.event(
            if ok { "job_completed" } else { "job_failed" },
            Json::obj().with("id", id).with("result", result),
        );
    }
    pub(super) fn cancel_work(&mut self, s: &Snapshot, why: &str) {
        if let Some((id, result)) = self.workshop.cancel(s, why) {
            self.jobs.finish(&id, JobState::Cancelled, result);
        }
        if let Some(id) = self.eat_job.take() {
            self.eating = None;
            self.jobs
                .finish(&id, JobState::Cancelled, Json::obj().with("reason", why));
        }
    }
    pub(super) fn work_tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Controls {
        let out = self.workshop.tick(s, w);
        for (kind, data) in out.events {
            self.event(&kind, data);
        }
        if let Some((id, ok, result)) = out.finished {
            self.finish_work(&id, ok, result);
        }
        out.controls.unwrap_or_default()
    }
    pub(super) fn work_tool(
        &mut self,
        tool: &str,
        a: &Json,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Json {
        match tool {
            "crafting.list_recipes" => {
                let filter = a.s("item").unwrap_or("").to_lowercase();
                let items = s
                    .recipes
                    .iter()
                    .filter(|r| r.result.contains(&filter))
                    .take(a.i("limit").unwrap_or(32).clamp(1, 128) as usize)
                    .map(|r| {
                        Json::obj()
                            .with("recipe", r.id.as_str())
                            .with("result", r.result.as_str())
                            .with("count", r.result_count)
                            .with("ingredients", r.ingredients.clone())
                            .with("fitsInventory", r.fits_2x2())
                    })
                    .collect::<Vec<_>>();
                Json::obj()
                    .with("recipes", items)
                    .with("total", s.recipes.len())
            }
            "crafting.get_status" | "station.status" => self.workshop.status(s),
            "crafting.cancel" | "furnace.cancel" => {
                let expected = if tool == "crafting.cancel" {
                    "crafting.craft"
                } else {
                    "furnace.smelt"
                };
                let Some(job) = self.jobs.running().filter(|j| j.tool == expected) else {
                    return Json::obj().with("cancelled", false);
                };
                self.call_inner(
                    "agent.job_cancel",
                    &Json::obj().with("id", job.id.clone()),
                    s,
                    w,
                )
            }
            _ if Workshop::handles(tool) => {
                let auto = format!("{}-{}-{}", tool, s.tick, self.events.cursor());
                self.start_work(tool, a, a.s("requestId").unwrap_or(&auto), s, w)
            }
            _ => err("unknown_tool", tool),
        }
    }
}
