//! Desktop labels. Only source UI strings pass through this table, never
//! user data, configuration keys, transfer commands or server messages.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Fr,
    Es,
    De,
    #[default]
    #[serde(other)]
    En,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::En, Self::Fr, Self::Es, Self::De];
    pub fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::De => "Deutsch",
        }
    }
    #[rustfmt::skip]
    pub fn text(self, source:&str)->&str {
        if self==Self::En{return source;}
        let labels = match source {
            "Language" => ["Langue", "Idioma", "Sprache"],
            "Welcome to TorrentNG" => ["Bienvenue dans TorrentNG", "Te damos la bienvenida a TorrentNG", "Willkommen bei TorrentNG"],
            "Choose whether this app runs its bundled engine or connects to a TorrentNG server." => ["Choisissez le moteur intégré ou un serveur TorrentNG.", "Elige entre el motor integrado y un servidor TorrentNG.", "Wählen Sie den integrierten Dienst oder einen TorrentNG-Server."],
            "This computer — run the bundled TorrentNG engine" => ["Cet ordinateur avec le moteur intégré", "Este equipo con el motor integrado", "Auf diesem Rechner mit integriertem Dienst"],
            "Another machine — connect to a TorrentNG server" => ["Autre ordinateur avec un serveur TorrentNG", "Otro equipo con servidor TorrentNG", "Anderer Rechner mit TorrentNG-Server"],
            "Finished downloads stay on this computer. The local engine will save them to {}." => ["Les fichiers téléchargés restent sur cet ordinateur dans {}.", "Las descargas se guardarán en este equipo en {}.", "Downloads werden auf diesem Rechner in {} gespeichert."],
            "Port, memory, engine detection, and autostart use their defaults. You can change them later in Settings." => ["Le port, la mémoire, la détection du moteur et le démarrage automatique utilisent les valeurs par défaut. Vous pouvez les modifier dans les paramètres.", "El puerto, la memoria, la detección del motor y el inicio automático usan los valores predeterminados. Puedes cambiarlos en Ajustes.", "Port, Speicher, Diensterkennung und Autostart verwenden die Standardwerte. Sie können diese später in den Einstellungen ändern."],
            "The remote TorrentNG server owns its transfers, storage, and files. Use its reachable HTTPS address and API token." => ["Le serveur distant gère les transferts, le stockage et les fichiers. Utilisez son adresse HTTPS et son jeton API.", "El servidor remoto gestiona las transferencias, el almacenamiento y los archivos. Usa su dirección HTTPS y su token de API.", "Der entfernte Server verwaltet Übertragungen, Speicher und Dateien. Verwenden Sie seine HTTPS-Adresse und sein API-Token."],
            "Backend" => ["Moteur", "Motor", "Dienst"],
            "Download folder" => ["Dossier de téléchargement", "Carpeta de descargas", "Downloadordner"],
            "Incomplete folder" => ["Dossier des fichiers incomplets", "Carpeta de descargas incompletas", "Ordner für unvollständige Downloads"],
            "Playback marker file" => ["Fichier témoin de lecture", "Archivo indicador de reproducción", "Markierungsdatei für Wiedergabe"],
            "VPN adapter" => ["Adaptateur VPN", "Adaptador VPN", "VPN-Adapter"],
            "HTTPS DNS address" => ["Adresse DNS via HTTPS", "Dirección DNS por HTTPS", "DNS-Adresse über HTTPS"],
            "Prioritize playback when ALSA audio is active" => ["Donner la priorité à la lecture audio ALSA", "Priorizar la reproducción con audio ALSA activo", "Wiedergabe bei aktivem ALSA-Ton bevorzugen"],
            "Leave optional paths blank to disable them. Finish staged downloads before changing folders." => ["Laissez les chemins facultatifs vides pour les désactiver. Terminez les téléchargements avant de changer de dossier.", "Deja vacías las rutas opcionales para desactivarlas. Termina las descargas antes de cambiar de carpeta.", "Optionale Pfade zum Deaktivieren leer lassen. Downloads vor dem Ordnerwechsel abschließen."],
            "Install VPN rules first. Both the adapter and an IP-based HTTPS DNS URL are required for protection." => ["Installez d’abord les règles VPN. Spécifiez l’adaptateur et une URL DNS HTTPS avec adresse IP.", "Instala primero las reglas de VPN. Indica el adaptador y una URL DNS HTTPS con dirección IP.", "Zuerst VPN-Regeln installieren. Für den Schutz sind Adapter und eine HTTPS-DNS-URL mit IP-Adresse erforderlich."],
            "Peer port" => ["Port des pairs", "Puerto de pares", "Peer-Port"],
            "Engine memory cap (MB)" => ["Limite de mémoire (Mo)", "Límite de memoria (MB)", "Speichergrenze (MB)"],
            "Engine binary" => ["Exécutable du moteur", "Ejecutable del motor", "Programmdatei des Dienstes"],
            "auto-detect" => ["détection automatique", "detección automática", "automatisch erkennen"],
            "Start the engine when the app opens" => ["Lancer le moteur au démarrage de l’application", "Iniciar el motor al abrir la aplicación", "Dienst beim Öffnen der App starten"],
            "Server URL" => ["URL du serveur", "URL del servidor", "Server-URL"],
            "API token" => ["Jeton API", "Token de API", "API-Token"],
            "Try a practice download…" => ["Essayer un téléchargement…", "Probar una descarga…", "Testdownload starten…"],
            "Continue" => ["Continuer", "Continuar", "Weiter"],
            "Settings" => ["Paramètres", "Ajustes", "Einstellungen"],
            "Theme" => ["Thème", "Tema", "Design"],
            "Apply" => ["Appliquer", "Aplicar", "Anwenden"],
            "Cancel" => ["Annuler", "Cancelar", "Abbrechen"],
            "+ Add" => ["+ Ajouter", "+ Añadir", "+ Hinzufügen"],
            "Speed…" => ["Vitesse…", "Velocidad…", "Tempo…"],
            "▶ Start" => ["▶ Démarrer", "▶ Iniciar", "▶ Start"],
            "⏹ Stop" => ["⏹ Arrêter", "⏹ Detener", "⏹ Stopp"],
            "Start" => ["Démarrer", "Iniciar", "Start"],
            "Stop" => ["Arrêter", "Detener", "Stopp"],
            "Queue" => ["File", "Cola", "Warteschlange"],
            "Move to top" => ["Placer en tête", "Mover al principio", "Ganz nach oben"],
            "Move up" => ["Monter", "Subir", "Nach oben"],
            "Move down" => ["Descendre", "Bajar", "Nach unten"],
            "Move to bottom" => ["Placer à la fin", "Mover al final", "Ganz nach unten"],
            "Recheck" => ["Vérifier", "Verificar", "Prüfen"],
            "This device cannot open the library. Use a viewer or operator profile." => ["Cet appareil ne peut pas ouvrir la bibliothèque. Utilisez un profil de lecture ou d’opérateur.", "Este dispositivo no puede abrir la biblioteca. Usa un perfil de lectura o de operador.", "Dieses Gerät kann die Bibliothek nicht öffnen. Verwende ein Lese- oder Bedienprofil."],
            "View only" => ["Lecture seule", "Solo lectura", "Nur lesen"],
            "Operator access" => ["Accès opérateur", "Acceso de operador", "Bedienzugriff"],
            "File list unavailable." => ["Liste des fichiers indisponible.", "Lista de archivos no disponible.", "Dateiliste nicht verfügbar."],
            "This library is empty." => ["Cette bibliothèque est vide.", "Esta biblioteca está vacía.", "Diese Bibliothek ist leer."],
            "Select a torrent to see its files." => ["Sélectionnez un torrent pour voir ses fichiers.", "Selecciona un torrent para ver sus archivos.", "Wähle einen Torrent, um seine Dateien zu sehen."],
            "Private trackers" => ["Trackers privés", "Rastreadores privados", "Private Tracker"],
            "Select up to 256 torrents." => ["Sélectionnez jusqu’à 256 torrents.", "Selecciona hasta 256 torrents.", "Wähle bis zu 256 Torrents."],
            "Current announce URL" => ["URL d’annonce actuelle", "URL de anuncio actual", "Aktuelle Announce-URL"],
            "Replacement announce URL" => ["Nouvelle URL d’annonce", "Nueva URL de anuncio", "Neue Announce-URL"],
            "Use two different HTTPS announce URLs on the same host and port." => ["Utilisez deux URL d’annonce HTTPS différentes sur le même hôte et le même port.", "Usa dos URL de anuncio HTTPS distintas con el mismo servidor y puerto.", "Verwende zwei unterschiedliche HTTPS-Announce-URLs mit demselben Host und Port."],
            "Connect to the server over HTTPS or loopback." => ["Utilisez HTTPS ou une adresse de bouclage pour joindre le serveur.", "Conéctate al servidor por HTTPS o una dirección de bucle local.", "Nutze HTTPS oder eine Loopback-Adresse für die Verbindung zum Server."],
            "Check access, private status and the exact current URL on every torrent." => ["Vérifiez les droits, le statut privé et l’URL actuelle exacte de chaque torrent.", "Revisa los permisos, el estado privado y la URL actual exacta de cada torrent.", "Prüfe für jeden Torrent die Berechtigungen, den privaten Status und die genaue aktuelle URL."],
            "Result uncertain. Check the tracker on each torrent before retrying." => ["Résultat incertain. Vérifiez le tracker de chaque torrent avant de réessayer.", "Resultado incierto. Revisa el rastreador de cada torrent antes de volver a intentarlo.", "Ergebnis unklar. Prüfe vor einem neuen Versuch den Tracker jedes Torrents."],
            "Selected torrents" => ["Torrents sélectionnés", "Torrents seleccionados", "Ausgewählte Torrents"],
            "Waiting for the server…" => ["En attente du serveur…", "Esperando al servidor…", "Warten auf den Server…"],
            "Changes are saved separately for each torrent." => ["Les modifications sont enregistrées séparément pour chaque torrent.", "Los cambios se guardan por separado para cada torrent.", "Die Änderungen werden für jeden Torrent einzeln gespeichert."],
            "Tier" => ["Niveau", "Nivel", "Stufe"],
            "Apply tracker changes" => ["Appliquer les modifications des trackers", "Aplicar cambios de rastreadores", "Tracker-Änderungen übernehmen"],
            "Confirmed changes" => ["Modifications confirmées", "Cambios confirmados", "Bestätigte Änderungen"],
            "Stopped. Check this torrent before retrying." => ["Opération interrompue. Vérifiez ce torrent avant de réessayer.", "Operación detenida. Comprueba este torrent antes de volver a intentarlo.", "Angehalten. Prüfe diesen Torrent vor einem neuen Versuch."],
            "Selection changed. Start a new review." => ["La sélection a changé. Relancez la vérification.", "La selección cambió. Inicia una revisión nueva.", "Auswahl geändert. Starte eine neue Prüfung."],
            "Review changes" => ["Vérifier les modifications", "Revisar cambios", "Änderungen prüfen"],
            "Close" => ["Fermer", "Cerrar", "Schließen"],
            "Reannounce" => ["Réannoncer", "Reanunciar", "Neu anmelden"],
            "Remove…" => ["Retirer…", "Quitar…", "Entfernen…"],
            "Tools…" => ["Outils…", "Herramientas…", "Werkzeuge…"],
            "Details" => ["Détails", "Detalles", "Details"],
            "Filters" => ["Filtres", "Filtros", "Filter"],
            "Search name or hash…  (Ctrl+F)" => ["Nom ou empreinte…  (Ctrl+F)", "Nombre o hash…  (Ctrl+F)", "Name oder Hash…  (Strg+F)"],
            "STATUS" => ["ÉTAT", "ESTADO", "STATUS"],
            "All" => ["Tous", "Todos", "Alle"],
            "Downloading" => ["Téléchargement", "Descargando", "Download"],
            "Seeding" => ["Partage", "Compartiendo", "Verteilen"],
            "Completed" => ["Terminé", "Completado", "Fertig"],
            "Incomplete" => ["Incomplet", "Incompleto", "Unvollständig"],
            "Active" => ["Actif", "Activo", "Aktiv"],
            "Inactive" => ["Inactif", "Inactivo", "Inaktiv"],
            "Stopped" => ["Arrêté", "Detenido", "Angehalten"],
            "Error" => ["Erreur", "Error", "Fehler"],
            "Checking" => ["Vérification", "Verificando", "Prüfung"],
            "Queued" => ["En attente", "En cola", "Wartend"],
            "Metadata" => ["Métadonnées", "Metadatos", "Metadaten"],
            "Finalizing" => ["Finalisation", "Finalizando", "Abschluss"],
            "Start your first download" => ["Lancez votre premier téléchargement", "Inicia tu primera descarga", "Ersten Download starten"],
            "Drop a torrent file here, or paste a link in Add." => ["Déposez un fichier torrent ici ou collez un lien dans Ajouter.", "Suelta aquí un archivo torrent o pega un enlace en Añadir.", "Torrent-Datei hier ablegen oder unter Hinzufügen einen Link einfügen."],
            "Open a torrent or paste a magnet…" => ["Ouvrir un torrent ou coller un lien magnet…", "Abrir un torrent o pegar un enlace magnet…", "Torrent öffnen oder Magnet-Link einfügen…"],
            "Finished downloads can keep sharing until you stop them." => ["Les téléchargements terminés peuvent être partagés jusqu’à leur arrêt.", "Las descargas completadas pueden seguir compartiéndose hasta que las detengas.", "Fertige Downloads können bis zum Anhalten weiter verteilt werden."],
            "Name" => ["Nom", "Nombre", "Name"],
            "Status" => ["État", "Estado", "Status"],
            "Size" => ["Taille", "Tamaño", "Größe"],
            "Progress" => ["Progression", "Progreso", "Fortschritt"],
            "Down" => ["Réception", "Bajada", "Empfang"],
            "Up" => ["Envoi", "Subida", "Senden"],
            "ETA" => ["Temps restant", "Tiempo restante", "Restzeit"],
            "Seeds" => ["Sources", "Semillas", "Seeder"],
            "Peers" => ["Pairs", "Pares", "Peers"],
            "Ratio" => ["Ratio", "Proporción", "Verhältnis"],
            "Added" => ["Ajouté", "Añadido", "Hinzugefügt"],
            "Copy info hash" => ["Copier l’empreinte", "Copiar hash", "Info-Hash kopieren"],
            "General" => ["Général", "General", "Allgemein"],
            "Files" => ["Fichiers", "Archivos", "Dateien"],
            "Trackers" => ["Trackers", "Rastreadores", "Tracker"],
            "Edit…" => ["Modifier…", "Editar…", "Bearbeiten…"],
            "Loading…" => ["Chargement…", "Cargando…", "Wird geladen…"],
            "Open download folder" => ["Ouvrir le dossier", "Abrir carpeta", "Ordner öffnen"],
            "Copy location" => ["Copier le chemin", "Copiar ruta", "Pfad kopieren"],
            "Copy public magnet" => ["Copier le lien magnet public", "Copiar enlace magnet público", "Öffentlichen Magnet-Link kopieren"],
            "Check transfer" => ["Vérifier le transfert", "Revisar transferencia", "Übertragung prüfen"],
            "Info hash" => ["Empreinte", "Hash", "Info-Hash"],
            "Remaining" => ["Restant", "Restante", "Verbleibend"],
            "Uploaded" => ["Envoyé", "Subido", "Gesendet"],
            "Peers / seeds" => ["Pairs / sources", "Pares / semillas", "Peers / Seeder"],
            "Save path" => ["Chemin", "Ruta de destino", "Speicherort"],
            "Category" => ["Catégorie", "Categoría", "Kategorie"],
            "Tags" => ["Étiquettes", "Etiquetas", "Schlagwörter"],
            "Unknown" => ["Inconnu", "Desconocido", "Unbekannt"],
            "Path" => ["Chemin", "Ruta", "Pfad"],
            "Verified" => ["Vérifié", "Verificado", "Geprüft"],
            "Priority" => ["Priorité", "Prioridad", "Priorität"],
            "Skip" => ["Ignorer", "Omitir", "Überspringen"],
            "High" => ["Haute", "Alta", "Hoch"],
            "Normal" => ["Normale", "Normal", "Normal"],
            "Local engine" => ["Moteur local", "Motor local", "Lokaler Dienst"],
            "Stop engine" => ["Arrêter le moteur", "Detener motor", "Dienst stoppen"],
            "Connecting…" => ["Connexion…", "Conectando…", "Verbindung…"],
            "Not connected" => ["Non connecté", "Sin conexión", "Nicht verbunden"],
            "Authentication failed" => ["Échec de l’authentification", "Error de autenticación", "Anmeldung fehlgeschlagen"],
            "Add torrent" => ["Ajouter un torrent", "Añadir torrent", "Torrent hinzufügen"],
            "Magnet links or torrent URLs (one per line)" => ["Liens magnet ou URL de torrents (un par ligne)", "Enlaces magnet o URL de torrents (uno por línea)", "Magnet-Links oder Torrent-URLs (einer pro Zeile)"],
            "Choose .torrent files…" => ["Choisir des fichiers .torrent…", "Elegir archivos .torrent…", ".torrent-Dateien auswählen…"],
            "Remove" => ["Retirer", "Quitar", "Entfernen"],
            "Save to (on the engine's machine)" => ["Enregistrer sur l’ordinateur du moteur", "Guardar en el equipo del motor", "Ziel auf dem Rechner des Dienstes"],
            "Browse…" => ["Parcourir…", "Examinar…", "Durchsuchen…"],
            "engine default" => ["par défaut", "predeterminado", "Standard"],
            "Start immediately" => ["Démarrer immédiatement", "Iniciar de inmediato", "Sofort starten"],
            "Add" => ["Ajouter", "Añadir", "Hinzufügen"],
            "Choose files…" => ["Choisir les fichiers…", "Elegir archivos…", "Dateien auswählen…"],
            "Choose files" => ["Choisir les fichiers", "Elegir archivos", "Dateien auswählen"],
            "Filter files" => ["Filtrer les fichiers", "Filtrar archivos", "Dateien filtern"],
            "Select matches" => ["Sélectionner les résultats", "Seleccionar coincidencias", "Treffer auswählen"],
            "Skip matches" => ["Ignorer les résultats", "Omitir coincidencias", "Treffer überspringen"],
            "Start selected" => ["Démarrer la sélection", "Iniciar selección", "Auswahl starten"],
            "Save selection" => ["Enregistrer la sélection", "Guardar selección", "Auswahl speichern"],
            "Leave paused" => ["Laisser en pause", "Dejar en pausa", "Pausiert lassen"],
            "Added paused. Closing this dialog leaves the torrent in your library." => ["Ajouté en pause. Si vous fermez cette fenêtre, le torrent reste dans votre bibliothèque.", "Se añadió en pausa. Al cerrar este diálogo, el torrent permanecerá en la biblioteca.", "Pausiert hinzugefügt. Beim Schließen bleibt der Torrent in Ihrer Bibliothek."],
            "Waiting for file names. No payload will start automatically." => ["En attente des noms de fichiers. Le téléchargement ne démarre pas automatiquement.", "Esperando los nombres de archivo. La descarga no se iniciará automáticamente.", "Warten auf Dateinamen. Der Download startet nicht automatisch."],
            "Remove torrents" => ["Retirer les torrents", "Quitar torrents", "Torrents entfernen"],
            "Undo" => ["Annuler", "Deshacer", "Rückgängig"],
            "Checking file ownership…" => ["Vérification des fichiers partagés…", "Comprobando archivos compartidos…", "Gemeinsame Dateien werden geprüft…"],
            "Also permanently delete downloaded files" => ["Supprimer aussi les fichiers téléchargés de façon définitive", "Eliminar también los archivos descargados de forma permanente", "Heruntergeladene Dateien ebenfalls endgültig löschen"],
            "Delete files permanently" => ["Supprimer définitivement", "Eliminar archivos definitivamente", "Dateien endgültig löschen"],
            "Remove and keep files" => ["Retirer en gardant les fichiers", "Quitar y conservar archivos", "Entfernen und Dateien behalten"],
            "Speed limits" => ["Limites de vitesse", "Límites de velocidad", "Geschwindigkeitsgrenzen"],
            "Use custom limits for all transfers" => ["Limiter la vitesse de tous les transferts", "Limitar todas las transferencias", "Alle Übertragungen begrenzen"],
            "Download" => ["Téléchargement", "Descarga", "Download"],
            "Upload" => ["Envoi", "Subida", "Upload"],
            "Save limits" => ["Enregistrer les limites", "Guardar límites", "Grenzen speichern"],
            "Interface size" => ["Taille de l’interface", "Tamaño de la interfaz", "Oberflächengröße"],
            "Default" => ["Par défaut", "Predeterminado", "Standard"],
            "Remove {} torrent(s) from the engine?" => ["Retirer {} torrent(s) du moteur ?", "¿Quitar {} torrent(s) del motor?", "{} Torrent(s) aus dem Dienst entfernen?"],
            "Keeping files. Removing entries in {} s." => ["Fichiers conservés. Retrait dans {} s.", "Se conservan los archivos. Se quitarán las entradas en {} s.", "Dateien bleiben erhalten. Einträge werden in {} s entfernt."],
            "Shared files protected. Only the library entries can be removed." => ["Fichiers partagés protégés. Seules les entrées peuvent être retirées.", "Archivos compartidos protegidos. Solo puedes quitar las entradas.", "Gemeinsame Dateien sind geschützt. Nur Einträge können entfernt werden."],
            "Space recovered is unknown on this file system." => ["Espace libéré inconnu sur ce système de fichiers.", "Se desconoce el espacio que se liberará en este sistema.", "Der frei werdende Speicherplatz ist unbekannt."],
            "Ownership check unavailable. Files will stay on disk." => ["Vérification impossible. Les fichiers seront conservés.", "No se pudo verificar el uso de los archivos. Se conservarán.", "Prüfung nicht möglich. Die Dateien bleiben erhalten."],
            "Estimated space recovered if deleted: {}" => ["Espace libéré estimé après suppression : {}", "Espacio estimado tras eliminar los archivos: {}", "Geschätzter freigegebener Speicherplatz: {}"],
            "Excludes {} hardlinked and {} unmeasured files. Snapshots may reduce savings." => ["Exclut {} liens physiques et {} fichiers non mesurés. Les instantanés peuvent réduire le gain.", "Se excluyen {} enlaces duros y {} archivos sin medir. Las instantáneas pueden reducir el ahorro.", "Ohne {} Hardlinks und {} ungemessene Dateien. Snapshots können den Gewinn verringern."],
            "Recent completions" => ["Téléchargements terminés","Descargas completadas","Abgeschlossene Downloads"],
            "Selected files are ready." => ["Les fichiers choisis sont prêts.","Los archivos seleccionados están listos.","Die ausgewählten Dateien sind bereit."],
            "Downloads completed in the last 200 stored state changes. Times are UTC." => ["Téléchargements terminés parmi les 200 derniers changements d’état. Heures en UTC.","Descargas completadas en los últimos 200 cambios de estado. Horas en UTC.","Abschlüsse in den letzten 200 Statusänderungen. Zeitangaben in UTC."],
            "No recent completions were recorded." => ["Aucun téléchargement terminé récemment.","No hay descargas completadas recientemente.","Keine neuen Abschlüsse gespeichert."],
            "Find in library" => ["Rechercher dans la bibliothèque","Buscar en la biblioteca","In Bibliothek suchen"],
            "Refresh" => ["Actualiser","Actualizar","Aktualisieren"],
            "Alert me when selected files are ready" => ["Me prévenir quand les fichiers sont prêts","Avisar cuando los archivos estén listos","Benachrichtigen, wenn Dateien bereit sind"],
            "Checks every 30 seconds, even when minimized. Alerts omit file names." => ["Vérification toutes les 30 secondes, même en arrière-plan. Notifications sans noms de fichiers.","Se comprueba cada 30 segundos, incluso al minimizar. Los avisos omiten los nombres.","Prüfung alle 30 Sekunden, auch im Hintergrund. Meldungen ohne Dateinamen."],
            _=>return source,
        };
        match self{Self::Fr=>labels[0],Self::Es=>labels[1],Self::De=>labels[2],Self::En=>source}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_roundtrips_and_unknown_messages_use_english() {
        for lang in Language::ALL {
            let mut config = crate::config::Config::new();
            config.language = lang;
            let saved = toml::to_string(&config).unwrap();
            assert_eq!(crate::config::Config::parse(&saved).unwrap().language, lang);
            assert_eq!(lang.text("Example source."), "Example source.");
            assert_eq!(lang.text("Finished downloads stay on this computer. The local engine will save them to {}.").matches("{}").count(),1);
            if lang != Language::En {
                assert_ne!(lang.text("Add torrent"), "Add torrent");
            }
        }
        assert_eq!(
            crate::config::Config::parse("language = 'newlanguage'")
                .unwrap()
                .language,
            Language::En
        );
    }
}
