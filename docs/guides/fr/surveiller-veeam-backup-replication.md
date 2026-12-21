---
title: "Comment surveiller Veeam Backup & Replication"
description: "Sachez pour chaque travail Veeam si sa dernière exécution a réussi, quand date son dernier succès, combien de temps il a pris et ce qu’il a écrit, et soyez alerté quand un travail échoue ou est trop ancien, avec le contrôle veeam prêt à l’emploi de MonitorFlow."
slug: surveiller-veeam-backup-replication
lang: fr
translation: monitor-veeam-backup-replication
---

# Comment surveiller Veeam Backup & Replication

Veeam Backup & Replication sauvegarde les VM et les serveurs de tout un site, et ses échecs restent silencieux jusqu’au jour où il faut restaurer. Un travail échoue chaque nuit parce qu’une VM a été déplacée, un dépôt est plein, une copie de sauvegarde s’est arrêtée après un changement de mot de passe, un travail désactivé pour une maintenance n’a jamais été réactivé : chacun se voit dans la console, que personne n’ouvre chaque matin. MonitorFlow lit l’API du serveur de sauvegarde toutes les 10 minutes et vous dit quel travail a échoué ou est trop ancien.

## Pourquoi c’est important

Veeam envoie un e-mail après chaque travail seulement si on l’a configuré, sur chaque travail, avec un serveur de mail qui marche encore, et rien du tout quand un travail ne tourne pas. Lire ces e-mails chaque matin pour de nombreux clients prend du temps, et un e-mail absent passe facilement inaperçu. MonitorFlow garde un état par travail, alerte sur ceux qui ont besoin de vous, et alerte quand un travail n’a pas réussi depuis trop longtemps, quelle qu’en soit la raison.

## Ce que MonitorFlow vérifie

### Le contrôle veeam

L’entrée « Veeam Backup & Replication » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») fonctionne avec Veeam Backup & Replication 12 ou plus récent. Elle lit l’API REST du serveur de sauvegarde, sur le port 9419, avec un compte qui a le rôle **Veeam Backup Viewer** : il ne lance, n’arrête et ne modifie jamais rien. Le contrôle tourne depuis l’agent du serveur de sauvegarde, qui appelle `127.0.0.1`, ou depuis une sonde : le serveur central ou un relais du site. Toutes les 10 minutes, il :

1. se connecte avec le compte et son mot de passe ;
2. lit chaque travail et son état ;
3. lit les sessions des huit derniers jours, pour connaître la dernière exécution de chaque travail, son dernier succès et leur durée ;
4. lit ce que la dernière session réussie de chaque travail a transféré ;
5. se déconnecte.

Il n’analyse jamais de journal. Chaque travail est une instance nommée comme Veeam l’affiche, par exemple `Nightly VMs`, avec les étiquettes `type` (le genre de travail selon Veeam, comme `Backup` ou `BackupCopy`) et `repository` quand le travail a un dépôt. Les travaux Veeam Agent pour Windows ou Linux gérés par le serveur de sauvegarde y sont aussi des travaux : ils sont surveillés de la même façon. Un Veeam Agent pour Linux qui sauvegarde seul a son propre contrôle : voir [Comment surveiller Veeam Agent pour Linux](surveiller-veeam-agent-pour-linux.md).

Les métriques portent le nom du contrôle, `veeam` par défaut :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_veeam_up` | 1 quand l’API a répondu ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_veeam_jobs` | Le nombre de travaux trouvés, y compris ceux qui n’ont jamais tourné |
| `monitorflow_veeam_job_status` | Par travail, sa dernière exécution terminée : 0 réussie, 1 réussie avec avertissements, 2 échouée (étiquette `error` avec le message de Veeam) |
| `monitorflow_veeam_job_success_age_seconds` | Secondes depuis la fin de la dernière exécution réussie du travail, avec ou sans avertissements |
| `monitorflow_veeam_job_duration_seconds` | La durée de la dernière exécution |
| `monitorflow_veeam_job_written_bytes` | Ce que la dernière exécution réussie a transféré |

La taille est la taille transférée de la session : ce qui est parti vers le dépôt après compression et déduplication, comme la console l’affiche dans « Transferred » pour la session. Une sauvegarde complète écrit bien plus qu’une incrémentale : la taille se lit plutôt comme une tendance.

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_veeam_up` (l’API répond) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_veeam_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_veeam_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_veeam_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient aux travaux quotidiens : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte d’absence de données se déclenche quand un travail ne remonte plus rien pendant un jour, comme un travail renommé ou supprimé : son ancien nom ne remonte plus.

**Quelques détails.** Un travail dont la dernière session a plus de huit jours, comme un travail mensuel, est lu depuis son seul état : le résultat de sa dernière exécution, daté du début de celle-ci, sans durée ni taille. Un travail qui échoue chaque jour depuis plus de huit jours n’a plus de succès dans les sessions lues, donc pas d’âge : son alerte d’échec le couvre. Un travail qui n’a jamais tourné ne remonte rien avant sa première exécution. Un travail désactivé est quand même lu : son alerte d’âge se déclenche quand son dernier succès devient trop ancien, ce que vous voulez quand quelqu’un a oublié de le réactiver.

## Lui donner un compte en lecture seule

Le compte est un compte Windows, local au serveur de sauvegarde ou du domaine, avec seulement le rôle **Veeam Backup Viewer** dans Veeam. Il n’a pas besoin d’être administrateur du serveur.

1. Sur le serveur de sauvegarde, dans PowerShell en administrateur, créez un compte local (ou prenez un compte du domaine fait pour cela) :

   ```powershell
   $password = Read-Host -AsSecureString "Password"
   New-LocalUser -Name monitorflow -Password $password -PasswordNeverExpires -Description "MonitorFlow, reads Veeam jobs"
   ```

2. Dans la console Veeam, ouvrez le menu principal, puis « Users and Roles ». Cliquez sur « Add », saisissez `VBR01\monitorflow` (le nom du serveur, puis le compte) et choisissez le rôle « Veeam Backup Viewer ».
3. Si l’authentification multifacteur est activée pour la console, marquez le compte comme compte de service dans la même fenêtre : l’API ne peut pas répondre à un second facteur.

Le rôle Backup Viewer voit les travaux et les sessions et ne modifie rien. Avec un rôle qui ne peut pas lire l’API, le contrôle indique `permission`.

**Le certificat.** L’API REST utilise le certificat du serveur de sauvegarde, que Veeam crée auto-signé à l’installation. Sauf si vous lui en avez donné un que votre agent ou votre sonde reconnaît, copiez son empreinte SHA-256. Le plus simple : ajoutez le contrôle sans elle. Sa première exécution échoue avec `tls` et son erreur affiche l’empreinte, que vous collez ensuite dans le contrôle. Depuis une machine Linux qui joint le serveur, cette commande l’affiche aussi :

```sh
openssl s_client -connect vbr01.example.com:9419 </dev/null 2>/dev/null | openssl x509 -noout -fingerprint -sha256
```

**Le pare-feu.** Depuis une sonde, le serveur central ou le relais doit joindre le port 9419 du serveur de sauvegarde, à travers le pare-feu Windows et tout pare-feu entre les deux.

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur de sauvegarde Veeam et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `veeam` dans « Trouver un contrôle », puis choisissez « Veeam Backup & Replication ».
3. Gardez `127.0.0.1` dans « Adresse » et `9419` dans « Port ».
4. Saisissez `VBR01\monitorflow` dans « Nom d’utilisateur » et son mot de passe dans « Mot de passe ». Collez l’empreinte dans « Empreinte du certificat », deux-points permis, ou laissez-la vide pour l’instant.
5. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

Le mot de passe est gardé scellé sur le serveur central, chiffré comme ses autres secrets. Il n’est plus jamais affiché, jamais écrit dans un journal ni dans le journal d’audit, et n’est donné qu’à l’agent, au serveur central ou au relais qui fait le contrôle, par son lien chiffré. Le certificat est toujours vérifié, par les autorités reconnues de la machine qui vérifie ou par l’empreinte : il n’y a pas moyen de s’en passer, car le mot de passe partirait alors chez quiconque répond. Un mot de passe gardé ne suit jamais le contrôle vers une autre adresse ou un autre port : changez-les et redonnez le mot de passe.

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre.

### Où tourne le contrôle

« Vérifié depuis » choisit qui se connecte :

- « L’agent de ce serveur » (par défaut) : l’agent du serveur de sauvegarde se connecte à `127.0.0.1`.
- « Le serveur central », ou « Relais » suivi du nom d’un relais du site : quand l’agent n’est pas sur le serveur de sauvegarde. Saisissez le nom ou l’adresse du serveur de sauvegarde dans « Adresse ».

Un serveur de sauvegarde Veeam sans agent, comme la Veeam Software Appliance sous Linux, s’ajoute comme équipement : dans « Parc », cliquez sur « Ajouter », puis sur « Ajouter un équipement », et sur sa page choisissez « Ajouter un contrôle », puis « Veeam Backup & Replication ». Le contrôle tourne alors depuis le serveur central ou un relais, vers l’adresse de l’équipement.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "veeam",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "host": "127.0.0.1",
    "port": "9419",
    "user": "VBR01\\monitorflow",
    "password": "le-mot-de-passe-du-compte",
    "fingerprint": "3f:9c:..."
  },
  "default_alerts": true
}
```

Pour le faire tourner depuis une sonde, ajoutez `"probe": "central"` ou l’ID du relais, avec l’adresse du serveur de sauvegarde dans `host`. `GET /api/v1/check-templates` liste chaque métrique et alerte de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Pour donner un délai plus long à un travail hebdomadaire, ajoutez une alerte pour son instance : ouvrez l’alerte d’âge depuis son incident, ou par l’API, avec le nom du travail en instance :

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_veeam_job_success_age_seconds",
  "instance": "Weekly file servers",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

691 200 et 1 296 000 secondes font 8 et 15 jours. Une copie de sauvegarde qui tourne toutes les heures peut recevoir un délai plus court de la même façon, avec 7 200 et 14 400.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Une alerte critique que personne n’acquitte en 15 minutes part aussi aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique le contrôle, le travail, sa valeur, et le serveur avec son site :

```
Critical: veeam_job_status Nightly VMs is 2 on vbr01 (paris)
Warning: veeam_job_success_age_seconds Backup copy to offsite is 100800 on vbr01 (paris)
Critical: veeam_up is 0 on vbr01 (paris)
```

Quand `veeam_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots de Veeam, sans jamais le mot de passe :

| `reason` | Que vérifier |
| --- | --- |
| `login` | Veeam a refusé le compte : son nom (`DOMAINE\nom` ou `nom@domaine`) ou son mot de passe est faux, le compte est verrouillé ou son mot de passe a expiré, ou il demande un second facteur |
| `permission` | Le compte ne peut pas lire l’API : donnez-lui le rôle Veeam Backup Viewer |
| `tls` | Le certificat n’est pas reconnu, ou a changé depuis que l’empreinte a été donnée : l’erreur affiche son empreinte actuelle. Un certificat renouvelé demande la nouvelle |
| `connect` | Rien ne répond à l’adresse et au port : le service de l’API REST de Veeam est arrêté, un pare-feu, ou une mauvaise adresse |
| `timeout` | Pas de réponse en 2 minutes |
| `protocol` | Une réponse que le contrôle ne comprend pas, comme la page d’un proxy au lieu de l’API |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **La session :** dans la console Veeam, « Home › Last 24 Hours › Failed » liste les sessions échouées ; ouvrez-en une pour voir quelle VM ou quel serveur a échoué, et pourquoi.
2. **L’espace :** « Backup Infrastructure › Backup Repositories » montre le remplissage de chaque dépôt.
3. **Un travail trop ancien :** vérifiez que le travail est activé et planifié, et que le serveur de sauvegarde tournait à son heure.
4. **Le compte :** après un changement de mot de passe du compte, mettez à jour celui du contrôle.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
