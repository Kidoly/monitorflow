---
title: "Comment vérifier que personne n’a modifié le journal d’audit de MonitorFlow"
description: "Vérifiez que chaque entrée du journal d’audit est restée telle qu’elle a été écrite, sur la page Journal d’audit, par une commande ou par l’API, et gardez un hash ailleurs pour voir plus tard si des entrées ont disparu."
slug: verifier-le-journal-d-audit
lang: fr
translation: verify-the-audit-log
---

# Comment vérifier que personne n’a modifié le journal d’audit de MonitorFlow

MonitorFlow écrit chaque changement dans son journal d’audit : qui a fait quoi, quand, et sur quoi. Le rôle de base de données du serveur central peut ajouter des entrées et les lire, jamais les modifier ni les supprimer. Quelqu’un qui a le mot de passe du propriétaire de la base, ou les fichiers de la base, pourrait tout de même modifier le journal dans le dos de MonitorFlow. C’est pourquoi chaque entrée porte le hash de l’entrée précédente et le sien : une entrée modifiée, supprimée ou ajoutée en dehors de MonitorFlow rompt la chaîne, et une vérification trouve où.

  Ce que vous obtenez

- **Une réponse simple sur la page Journal d’audit**, pour les administrateurs globaux : « Journal d’audit intact », ou la première entrée où la chaîne est rompue, et pourquoi.
- **Une commande sur le serveur central** qui dit la même chose et sort avec le code 1 quand la chaîne est rompue, pour un script ou une tâche planifiée.
- **La même réponse dans l’API publique** : `GET /api/v1/audit-log/chain`.
- **Rien à configurer.** Chaque nouvelle entrée est chaînée au moment où elle est écrite.

  Avant de commencer

- Un compte d’administrateur global. Une clé d’API doit couvrir le domaine Administration.
- Pour la commande, un terminal sur la machine du serveur central, en root ou membre de son groupe `docker`.

  Vérifier la chaîne

**Sur la page.** Ouvrez **Remédiation › Journal d’audit**. Au-dessus de la liste, une ligne dit soit « Journal d’audit intact : 2 252 entrées vérifiées. », soit où la chaîne est rompue : le numéro de l’entrée, quand elle a été écrite, son action, et pourquoi. Une vérification lit tout le journal : le serveur central vérifie donc au plus une fois par minute et donne la même réponse entre-temps.

**Par une commande.** Depuis `/opt/monitorflow` sur la machine du serveur central :

```sh
sudo docker compose -f deploy/docker-compose.yml exec server monitorflow-server audit verify
```

Elle ne change rien et prend environ une seconde pour 200 000 entrées. Sa réponse est en anglais :

```
Audit log intact: 1840 entries chained since 2027-01-13T17:00:00Z, 412 entries from before covered by the anchor. Hash of the newest entry: 5f1d0c3be2a94c7781f6e0d2b8a31c4e9d07f6a2b5c8e1d4f7a0b3c6d9e2f5a8.
```

**Par l’API.** `GET /api/v1/audit-log/chain` répond `valid`, le nombre d’entrées et, pour une rupture, `reason` et `broken_at`. `head_hash` est le hash de l’entrée la plus récente.

  Quand la chaîne est rompue

Rien de ce qu’on fait dans MonitorFlow ne peut la rompre : quelqu’un a écrit directement dans la base. La raison dit comment :

| Sur la page | Dans l’API | Ce qui s’est passé |
| --- | --- | --- |
| elle a été modifiée après son écriture | `hash` | L’entrée ne correspond plus à son propre hash. |
| elle ne suit pas l’entrée précédente | `prev_hash` | L’entrée précédente a été modifiée et a reçu un nouveau hash, ou des entrées entre les deux ont été supprimées. |
| des entrées ont été supprimées avant elle | `gap` | Des entrées ont été supprimées au milieu du journal. |
| elle a été écrite avec la chaîne désactivée | `unchained` | L’entrée a été ajoutée avec le déclencheur de la chaîne désactivé. |
| rompue parmi les entrées écrites avant sa mise en place | `anchor` | Une entrée plus ancienne que la chaîne a été modifiée, supprimée ou ajoutée. |

À regarder en premier :

1. Qui a le mot de passe du propriétaire de la base (`POSTGRES_PASSWORD` dans `deploy/.env`), un shell sur la machine, ou une copie de ses disques.
2. L’entrée dans la sauvegarde la plus récente d’avant l’heure affichée, restaurée sur une autre machine, pour voir ce qu’elle disait.

MonitorFlow ne réécrit jamais le journal : la rupture reste, et la vérification continue de la signaler. Elle ne montre que la première rupture : gardez une sauvegarde d’avant.

  Garder un hash ailleurs

Une chaîne dont on a supprimé les entrées les plus récentes est plus courte, et elle se vérifie toujours. Pour le remarquer, copiez de temps en temps le hash de l’entrée la plus récente (la fin de la réponse de la commande, ou `head_hash`) hors du serveur central, par exemple depuis une tâche nocturne. Plus tard, vérifiez que l’entrée est toujours là :

```sh
sudo docker compose -f deploy/docker-compose.yml exec postgres psql -U monitorflow -d monitorflow \
  -c "SELECT seq, id, occurred_at FROM audit_log WHERE hash = decode('<hash>', 'hex')"
```

Aucune ligne veut dire que cette entrée, et peut-être celles d’après, a été supprimée ou réécrite.

  Après une restauration

Restaurer une sauvegarde remet le journal tel qu’il était, chaîne comprise, et il se vérifie toujours. Les entrées écrites après la sauvegarde ont disparu, et seul un hash gardé avant le montre. Ne restaurez que des sauvegardes entières : des tables restaurées à part, ou des entrées chargées à la main, rompent la chaîne.

  Les entrées d’avant la chaîne

Les entrées écrites avant la mise à jour qui a apporté la chaîne n’ont pas de hash à elles. Quand cette mise à jour a tourné, un seul hash a été calculé sur toutes, dans l’ordre, et la première entrée chaînée le suit. Une vérification dit donc que l’une d’elles a changé, pas laquelle.

La conception est dans l’[ADR-0236](../../adr/0236-hash-chained-audit-log.md).
