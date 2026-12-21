---
title: "Comment surveiller Docker"
description: "Suivez chaque conteneur Docker ou Podman : s’il tourne, ses redémarrages, son contrôle de santé, si son image n’est pas à jour, son processeur et sa mémoire, et soyez alerté quand le moteur ou un conteneur s’arrête."
slug: surveiller-docker
lang: fr
translation: monitor-docker
---

# Comment surveiller Docker

Quand le moteur Docker s’arrête, tous les conteneurs du serveur s’arrêtent avec lui, et un seul conteneur peut planter en boucle pendant que le serveur semble aller bien. MonitorFlow surveille chaque conteneur, le moteur et l’environnement d’exécution en dessous, les ports publiés par vos conteneurs, ainsi que le disque et la mémoire qu’ils partagent.

## Pourquoi c’est important

Le moteur s’arrête plus souvent qu’on ne le croit : une mise à jour qui le redémarre avec une configuration refusée, une modification de `daemon.json`, un `/var/lib/docker` plein, le noyau qui le tue faute de mémoire. Les conteneurs configurés pour redémarrer ne reviennent que si le moteur revient. Un conteneur peut aussi, de son côté, s’arrêter, redémarrer à quelques secondes d’intervalle, échouer à son contrôle de santé ou atteindre sa limite de mémoire. Pendant ce temps, le serveur répond au ping et semble sain : ce sont les utilisateurs de l’application qui découvrent la panne.

Les mises à jour ont aussi leur piège : `docker pull` ou `docker build` change l’image que désigne un tag, pas les conteneurs créés à partir de lui. Ils continuent de tourner sur l’ancienne image tant qu’on ne les recrée pas : le correctif téléchargé ne tourne pas.

## Ce que MonitorFlow vérifie

### Le contrôle des conteneurs Docker

Le contrôle « Conteneurs Docker » du catalogue (un « Contrôle d’application ») lit l’API du moteur local toutes les minutes, sur les serveurs Linux qui ont l’agent. Pour chaque conteneur surveillé, il relève :

- s’il tourne, avec son image et son état ; un conteneur en cours de redémarrage compte comme arrêté, bien que Docker le dise en marche entre deux tentatives ;
- ses redémarrages, au total et depuis le contrôle précédent ;
- son contrôle de santé, s’il en a un : 0 sain, 1 en démarrage, 2 en échec ;
- si son image n’est pas à jour (voir plus bas) ;
- sa part du temps processeur de la machine, et sa mémoire par rapport à sa limite.

Il compte aussi les conteneurs surveillés qui tournent, ceux qui ne tournent pas et ceux dont l’image n’est pas à jour, et indique si le moteur répond.

**Quels conteneurs sont surveillés** dépend de leur politique de redémarrage. Un conteneur qui tourne, redémarre ou est en pause l’est toujours. Une fois arrêté :

| Politique de redémarrage | Conteneur arrêté |
| --- | --- |
| `always`, `unless-stopped` | Surveillé, et compté comme arrêté : il est censé tourner |
| `on-failure` | Surveillé s’il s’est terminé sur une erreur : Docker a renoncé à le redémarrer. Laissé de côté s’il s’est terminé avec 0, son travail fait |
| `no` (par défaut dans Docker) | Laissé de côté : un conteneur lancé à la main ou une seule fois |

Un conteneur censé tourner que vous arrêtez exprès déclenche l’alerte comme les autres, car Docker ne dit pas qui l’a arrêté. Pour ne plus le surveiller, supprimez-le (`docker rm <nom>`) ou passez sa politique à `no` (`docker update --restart no <nom>`), puis cliquez sur « Résoudre » dans son incident : un conteneur qui n’est plus remonté garde son incident ouvert. « Conteneurs » restreint la liste avec une expression régulière sur leurs noms.

**Image pas à jour :** le contrôle demande au moteur quelle image désigne maintenant le tag de chaque conteneur (`nginx:1`), et remonte 1 quand ce n’est pas l’image sur laquelle le conteneur tourne, après un `docker pull` ou un `docker build` sans recréation du conteneur. Seules les images présentes sur la machine sont comparées : le registre n’est jamais interrogé, donc ni adresse ni mot de passe de registre ne sont nécessaires, et une image mise à jour sur le registre mais pas encore téléchargée n’est pas vue. Un conteneur créé depuis un condensé (`nginx@sha256:<condensé>`) est toujours à jour. Quand le tag ne désigne plus aucune image (supprimée depuis), le contrôle ne peut pas trancher et ne remonte rien pour ce conteneur.

Les métriques portent le nom du contrôle : `monitorflow_docker_up`, `monitorflow_docker_container_running`, etc. (avec un autre nom de contrôle, ce nom remplace `docker`). Les métriques de chaque conteneur portent son nom.

Avec « Ajouter les alertes recommandées » activé, ces alertes l’accompagnent :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_docker_up` (le moteur répond) | Aucun | Sous 1 | 2 minutes |
| `monitorflow_docker_container_running` (par conteneur) | Aucun | Sous 1 | 2 minutes |
| `monitorflow_docker_container_restarts` (par conteneur, depuis le contrôle précédent) | Au-delà de 0 | Aucun | Tout de suite |
| `monitorflow_docker_container_health` (par conteneur) | Aucun | 2 ou plus (en échec) | 2 minutes |
| `monitorflow_docker_container_memory_ratio` (par conteneur) | Au-delà de 0,9 (90 %) | Aucun | 5 minutes |
| `monitorflow_docker_container_image_outdated` (par conteneur) | Au-delà de 0 | Aucun | 60 minutes |

L’heure d’attente sur l’alerte d’image laisse à une mise à jour qui télécharge puis recrée les conteneurs (`docker compose pull`, puis `docker compose up -d`) le temps de finir sans incident. Un contrôle Docker ajouté avant cette alerte remonte la métrique sans l’alerte : ajoutez-la par l’API avec `POST /api/v1/servers/{id}/thresholds` et `{"metric": "monitorflow_docker_container_image_outdated", "comparison": ">", "warning": 0, "duration_s": 3600}`, ou supprimez le contrôle et ajoutez-le de nouveau avec les alertes recommandées.

### Contrôles de service et de port

Le catalogue des contrôles en propose aussi de plus simples ; cherchez « docker », « containerd » ou « port » pour les trouver :

| Entrée du catalogue | Ce qu’elle fait | Alerte par défaut |
| --- | --- | --- |
| « Docker actif » | Le service systemd `docker` est actif. Métrique `service_docker_active`, 1 s’il est actif | Critique s’il s’arrête, pendant 1 minute |
| « containerd actif » | Le service systemd `containerd`, l’environnement d’exécution sous Docker et Kubernetes, est actif. Métrique `service_containerd_active` | Critique s’il s’arrête, pendant 1 minute |
| « Un port répond » | Un port publié par un conteneur, comme `8080`, accepte les connexions TCP. Métrique `port_8080_up` | Critique en cas d’échec, pendant 1 minute |

Ceux-ci n’ont besoin d’aucun accès au moteur. Un contrôle par port publié indique que l’application du conteneur répond, et c’est ce que voient les utilisateurs.

Deux contrôles intégrés comptent sur tout hôte Docker, sans configuration : l’espace disque, que remplissent images, volumes et journaux (avertissement au-delà de 85 %, critique au-delà de 95 %), et la mémoire disponible (avertissement sous 10 %, critique sous 5 %). Voir [espace disque](surveiller-espace-disque.md) et [CPU et mémoire](surveiller-cpu-memoire.md).

## Laisser l’agent lire le moteur

L’utilisateur de l’agent, `monitorflow`, n’a pas accès au socket Docker, volontairement : qui peut utiliser ce socket peut lancer un conteneur qui monte tout le disque, cet accès équivaut donc à être root sur la machine. Ne l’accordez que si vous l’acceptez. Le contrôle, lui, ne fait que lire (requêtes `GET`) : il ne démarre, n’arrête ni ne modifie jamais un conteneur.

Pour l’accorder, ajoutez l’utilisateur de l’agent au groupe `docker` et redémarrez l’agent :

```sh
sudo usermod -aG docker monitorflow
sudo systemctl restart monitorflow-agent
```

D’ici là, le contrôle indique `docker_up` à 0 avec la raison `permission`, et son erreur dit quoi lancer.

**Podman :** choisissez « Podman » dans « Moteur ». Le contrôle lit le socket du mode rootful, `/run/podman/podman.sock` : activez-le avec `sudo systemctl enable --now podman.socket`. Ce socket appartient à root ; pour que l’utilisateur de l’agent puisse l’ouvrir, donnez au socket un groupe de la même façon, par exemple avec `sudo systemctl edit podman.socket` et ces lignes, puis `sudo systemctl restart podman.socket` :

```ini
[Socket]
SocketGroup=monitorflow
SocketMode=0660
```

Le même avertissement s’applique : l’accès au socket Podman équivaut à être root. Podman sans root, dont le socket appartient à chaque utilisateur, n’est pas lu, pas plus que Docker sous Windows.

## Mise en place

Sur un serveur Linux, l’agent a peut-être déjà vu Docker : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « Docker is running » (ou « Docker is installed », pour un socket que rien n’a encore utilisé) et propose le contrôle du service et celui-ci, chacun avec ses alertes ; pour le socket de Podman, « Podman is installed » et ce contrôle avec « Podman ». Quand l’agent ne peut pas utiliser le socket, la recommandation indique « /var/run/docker.sock exists but the agent may not use it » et donne la commande ci-dessus, avec ce qu’elle implique : rien n’est accordé tant que vous ne l’avez pas lancée. Sinon :

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Dans l’onglet « Capteurs », choisissez « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `docker` et choisissez « Conteneurs Docker », le « Contrôle d’application ».
4. Laissez « Conteneurs » vide pour surveiller tous les conteneurs censés tourner, ou saisissez une expression régulière comme `^web-` pour ne surveiller que ceux dont le nom commence par `web-`.
5. Laissez « Ajouter les alertes recommandées » activé.
6. Sous « Ajouter à », choisissez « Ce serveur seulement », ou « Chaque serveur de » suivi du nom de son site si tous font tourner Docker, puis cliquez sur « Ajouter le contrôle ».

« Plus d’options » contient « Moteur » : « Docker » (par défaut, `/var/run/docker.sock`) ou « Podman ». Le contrôle tourne toujours sur l’agent du serveur lui-même, jamais depuis le serveur central ou un relais, car le socket est local.

Pour les contrôles plus simples, ajoutez « Docker actif » (« Service » contient `docker`) et « containerd actif » de la même façon, avec « Lever une alerte critique en cas d’échec » activé. Pour chaque port publié important, ajoutez « Un port répond » avec le port côté hôte, la partie gauche de `-p 8080:80`. Le contrôle se connecte à `127.0.0.1`, qui atteint les ports publiés sur toutes les adresses. Pour tout un site, ouvrez « Paramètres › Sites », cliquez sur « Alertes et contrôles » sous le site, puis sur « Ajouter un contrôle ».

### Par l’API

L’API publique ajoute le même contrôle : `POST /api/v1/servers/{id}/sensor_configs` avec le type, ses paramètres, et `default_alerts` pour ajouter les alertes recommandées. `GET /api/v1/check-templates` liste les métriques et alertes de chaque type.

```json
{
  "kind": "docker",
  "interval_ms": 60000,
  "params": { "engine": "docker", "containers": "^web-" },
  "default_alerts": true
}
```

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires. Dans l’onglet « Capteurs » du serveur, le contrôle Docker a sa propre ligne, avec le nombre de conteneurs surveillés et le pire état parmi eux, puis une ligne par conteneur, avec son état (« en marche » ou « arrêté ») et sa dernière heure. Cliquez sur un conteneur pour ouvrir sa page, puis sur « Modifier » : « Alerte » fixe si un conteneur arrêté est critique ou un avertissement, « Pendant au moins » le nombre de minutes que doit durer l’arrêt (un conteneur lent à démarrer après un déploiement peut demander 3 ou 5 minutes), et « Appliquer à » ce conteneur seul, chaque conteneur du serveur ou chaque serveur du site. « Fréquence » vaut pour tous les conteneurs : un seul contrôle les lit tous. Pour changer une autre alerte, ouvrez-la depuis son incident : « Voir le capteur » mène à la page de cette alerte, où « Modifier » ouvre le même formulaire, avec « Avertissement à » et « Critique à » pour les seuils. L’alerte de redémarrage se déclenche tout de suite exprès : un conteneur qui redémarre seul a planté.

Les contrôles de service et de port ont chacun leur ligne : ouvrez le menu de la ligne et choisissez « Modifier », où « Alerte » choisit critique ou avertissement. Pour un site, « Quand alerter » sur sa page « Alertes et contrôles » liste chaque alerte du site, une par ligne.

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site ; « Envoyer un test » le vérifie. Le même contrôle en échec sur plusieurs serveurs, après une mise à jour par exemple, part en un seul message. Une alerte critique que personne ne prend en charge dans les 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

```
Critical: docker_up is 0 on app-1 (paris)
Critical: docker_container_running web-1 is 0 on app-1 (paris)
Warning: docker_container_restarts web-1 is 1 on app-1 (paris)
Warning: docker_container_image_outdated web-1 is 1 on app-1 (paris)
Critical: service_docker_active docker.service is 0 on app-1 (paris)
Critical: port_8080_up is 0 on app-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, et le corps du message renvoie à l’alerte. Un message `Resolved:` suit la résolution.

Quand `docker_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne le détail :

| `reason` | Que vérifier |
| --- | --- |
| `connect` | Pas de socket du moteur : le moteur est arrêté, n’est pas installé, ou « Moteur » ne désigne pas le bon (pour Podman, `podman.socket` n’est pas activé) |
| `permission` | L’utilisateur de l’agent ne peut pas ouvrir le socket : voir « Laisser l’agent lire le moteur » plus haut |
| `timeout` | Le moteur n’a pas répondu à temps : il est peut-être bloqué ou surchargé |
| `protocol` | Le moteur a répondu par une erreur |

Cliquez sur « Prendre en charge », puis vérifiez :

1. **Pourquoi le moteur s’est arrêté :** `systemctl status docker` et `journalctl -u docker -n 50`, ou l’onglet « Journaux » du serveur.
2. **Le disque :** `df -h /var/lib/docker`, puis `docker system df` pour les images, volumes et cache de construction.
3. **Un conteneur arrêté ou qui redémarre :** `docker ps -a` montre son état, `docker logs <nom>` pourquoi, et `docker inspect <nom>` son code de sortie et s’il a été tué faute de mémoire (`OOMKilled`).
4. **Un conteneur dont le contrôle de santé échoue :** `docker inspect --format '{{json .State.Health}}' <nom>` montre les derniers résultats de son contrôle de santé.
5. **Une image pas à jour :** `docker inspect --format '{{.Config.Image}} {{.Image}}' <nom>` donne le tag du conteneur et l’image sur laquelle il tourne, et `docker image inspect --format '{{.Id}}' <tag>` l’image que le tag désigne maintenant. Recréez le conteneur pour qu’il la prenne : `docker compose up -d` dans son projet, ou `docker rm -f <nom>` puis le même `docker run`.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
