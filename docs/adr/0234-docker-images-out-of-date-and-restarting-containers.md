# ADR-0234: Docker images out of date, restarting containers, and stopped ones by restart policy

Date: 2026-12-21
Status: accepted; amends ADR-0183 (ready-made application checks)

## Context

The `docker` check of ADR-0183 reads each container's state, restarts, health check, processor and memory. Three gaps showed:

- **A container restarting in a loop read as running.** Docker keeps `State.Running` true between two restarts, with `State.Restarting` and the status `restarting`, so `container_running` stayed at 1. Only the restart warning said anything, and nothing critical fired while the application was down.
- **Stopped containers were watched by two policies only.** A stopped container counted when its restart policy was `always` or `unless-stopped`. One with `on-failure` whose retries ran out vanished from the check without an alert, although the engine had given up on it.
- **Images out of date did not show.** `docker pull` or `docker build` moves a tag to a new image, but the containers made from that tag keep the image they started with until they are made again (`docker compose up -d`, or removed and run again). A pull by a scheduled job, or by hand with the recreation forgotten, leaves the fix that was pulled not running, and nothing said so.

The owner wants these in V1 without asking registries: no network access from servers to registries, no registry credentials.

## Decision

**A restarting container does not run.** The status is `restarting` whenever `State.Restarting` is true, and `container_running` is 0 when the status is `restarting` or `paused`, whatever `State.Running` says. Such a container counts in `containers_stopped`. The default critical alert of ADR-0183 (`container_running` under 1 for 2 minutes) then covers a loop: Docker doubles its wait between restarts up to a minute, so a container that fails at once spends nearly all its time restarting. One that runs some seconds before each crash still reads 1 most of the time; the restart warning, at once, covers it as before.

**Stopped containers by restart policy.** A container that runs, restarts or is paused is always watched. Once stopped:

| Policy | Stopped container |
| --- | --- |
| `always`, `unless-stopped` | Watched, counted as stopped: it is meant to keep running |
| `on-failure` | Watched when its last exit code is not 0: the engine gave up restarting it. Left out when it exited with 0, its work done |
| `no`, or none | Left out: a container run by hand or once |

A container meant to run that a person stops raises the alert, as it already did for `always` and `unless-stopped`, and now for `on-failure` when the stop gave a non-zero exit code (a signal). The engine does not say who stopped a container. To stop watching one, a person removes it (`docker rm`) or sets its policy to `no` (`docker update --restart no`); a series no longer reported keeps its incident open (ADR-0017), resolved by hand (ADR-0225).

**Image out of date.** For each watched container, the check reads the reference it was made from (`Config.Image`, like `nginx:1`) and the image it runs on (`Image`), then asks the engine which image that reference names now: `GET /images/{reference}/json`, once per reference in a collection, at most one per watched container. The IDs are compared without their `sha256:` prefix, which Podman's answers may lack.

- `container_image_outdated`, per container (instance: its name, label `image`: the reference): 1 when the two differ, 0 when they match. No sample when the reference names no image any more (untagged or removed since; the engine answers 404, or anything but 200) or when it holds characters other than those of an image reference, which never go in a request path. An answer other than 200 leaves that one container without the metric; it does not fail the check.
- `containers_image_outdated`: the watched containers at 1.
- A container made from a digest (`nginx@sha256:...`) runs the image its reference names, so it is never out of date. A stopped watched container is compared too: started again, it would run its old image.
- **Default alert:** a warning when `container_image_outdated` is over 0 for 60 minutes. An image out of date is not an outage, and an update that pulls then makes the containers again (`docker compose pull` then `docker compose up -d`, or a tool doing the same) finishes within the hour without an incident.

**The `image` label** of `container_running` is now the reference from the inspection, as on the new metric. It came from the container list, where Docker replaces the reference with the image's ID once the tag has moved: the label changed exactly when the image went out of date.

**Not in V1.**

- Comparing with the registry: it needs each server to reach its registries, credentials for private ones, Docker Hub's rate limits and the digest per platform. Comparing on the machine catches the case people meet (pulled or built, not made again) without any of it. An image updated on the registry and not pulled is not seen.
- Docker on Windows and rootless Podman (a socket per user under `/run/user/<uid>`): unchanged from ADR-0183, the check reads Linux's Docker socket and Podman's rootful socket only.

Per-container metrics keep `per` `container` in the template, so a view of a check by instance shows one row per container, named after it.

## Consequences

- A crash loop now reads as stopped and raises the critical alert after 2 minutes; graphs of `container_running` show 0 during restarts where they showed 1.
- An `on-failure` container that gave up now shows and alerts, and so does one a person stopped with a signal.
- One more request per distinct image reference in each collection: a few on a typical host, 200 at most.
- Agents report the new metrics once updated. The new default alert is added, like the others, when a check is added with its recommended alerts: a Docker check added before has the metrics without the alert, which a person adds like any threshold (`POST /api/v1/servers/{id}/thresholds`). Thresholds are rows of their owner, never written by a migration.

## Alternatives considered

- **Reading the container list's `Image`, replaced by the image ID when the tag moved, instead of asking for each reference.** No extra request, but it is Docker's behaviour, not Podman's, and it cannot tell a moved tag from a removed one.
- **Asking the registry for the tag's digest.** Out of V1 for the reasons above.
- **Watching every stopped container, or those with no policy that exited with an error.** Each one-off `docker run` or script left behind would be an incident until removed.
- **An alert on the image at once, or in a few minutes.** It would fire between a pull and the recreation that follows in every scripted update.
