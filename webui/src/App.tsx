import { BridgeRecovery } from './components/SwarmSwitchPanel'
import { StorageFollowup } from './components/StorageFollowup'
import { forgetReceipt } from './lib/storageReceipts'
import { storeReviews } from './lib/pendingReviews'
import { LocalizedErrorText, LocalizedRichText, LocalizedText } from './lib/LocalizedText'
import { interfaceTextProps, selectedTorrentCountSource, translateInterface } from './lib/interfaceLocale'
import { Fragment, Suspense, lazy, useState, useCallback, useEffect, useId, type ReactNode } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTorrentsInfinite, flattenPages, useHealth } from './hooks/useTorrents'
import { useWebSocket } from './hooks/useWebSocket'
import { QuickFind } from './components/QuickFind'
import { SpeedDialog } from './components/SpeedDialog'
import { TorrentTable } from './components/TorrentTable'
import { FilterBar } from './components/FilterBar'
import { SavedViewsBar } from './components/SavedViewsBar'
import { TorrentDetail } from './components/TorrentDetail'
import { TorrentSelectionPanel } from './components/TorrentSelectionPanel'
import { isDetailPosition, type DetailPosition } from './components/DetailDockControls'
import { SharedFiles, useRemovalImpact, RemovalActions, RemovalWarning } from './components/TransferInsights'
import { AddTorrentDialog } from './components/AddTorrentDialog'
import { CategoriesPanel } from './components/CategoriesPanel'
import { TorrentSidebar } from './components/TorrentSidebar'
import { TrackerHealthPanel } from './components/TrackerHealthPanel'
import { TorrentToolbar } from './components/TorrentToolbar'
import { TorrentContextMenu, type ContextMenuState } from './components/TorrentContextMenu'
import { HelpDialog } from './components/HelpDialog'
import { StatusBar } from './components/StatusBar'
import { TorrentPropertiesDialog } from './components/TorrentPropertiesDialog'
import { AppearancePanel, type MediaInferenceMode } from './components/AppearancePanel'
import { BulkEditDialog } from './components/BulkEditDialog'
import { useDialogFocus } from './hooks/useDialogFocus'
import { api, AuthError, type ListParams, type LiveStats, type TorrentSummary } from './api/client'
import { PALETTES, applyTheme, findPalette, THEME_MODE_STORAGE_KEY, THEME_STORAGE_KEY, type ThemeMode } from './themes'
import { formatRegionalNumber, getRegionalLocale, setRegionalFormatPreference, useRegionalFormat } from './lib/localeFormat'
import { useInterfaceLanguage } from './lib/interfaceLocale'
import { getOidcProviderPresentation } from './lib/oidcProvider'

const EnginePanel = lazy(() => import('./components/EnginePanel').then(module => ({ default: module.EnginePanel })))
const StoragePanel = lazy(() => import('./components/StoragePanel').then(module => ({ default: module.StoragePanel })))
const MigrationPanel = lazy(() => import('./components/MigrationPanel'))
const UserAgentPanel = lazy(() => import('./components/UserAgentPanel').then(module => ({ default: module.UserAgentPanel })))
const CrashSafetyPanel = lazy(() => import('./components/CrashSafetyPanel').then(module => ({ default: module.CrashSafetyPanel })))
const RatioGroupsPanel = lazy(() => import('./components/RatioGroupsPanel').then(module => ({ default: module.RatioGroupsPanel })))
const WorkflowsPanel = lazy(() => import('./components/WorkflowsPanel').then(module => ({ default: module.WorkflowsPanel })))
const RssRulesPanel = lazy(() => import('./components/RssRulesPanel').then(module => ({ default: module.RssRulesPanel })))
const LogsPanel = lazy(() => import('./components/LogsPanel').then(module => ({ default: module.LogsPanel })))
const AuthPanel = lazy(() => import('./components/AuthPanel').then(module => ({ default: module.AuthPanel })))

type View = 'torrents' | 'settings'
type AuthState = 'checking' | 'authenticated' | 'unauthenticated'
type SettingsSection = 'library' | 'engine' | 'automation' | 'security' | 'support'
type SelectionMode = 'toggle' | 'replace' | 'range' | 'range-add'
type InterfaceMessage = { source: string; parameters?: Record<string, string | number> }
const MEDIA_INFERENCE_KEY = 'tng.mediaInference'
const DETAIL_AUTO_DISPLAY_KEY = 'tng.detailAutoDisplay'
const DETAIL_POSITION_KEY = 'tng.detailPosition'

function isEditableTarget(target: EventTarget | null): boolean {
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) {
    return true
  }
  return target instanceof HTMLElement && (target.isContentEditable || target.getAttribute('role') === 'textbox')
}

function utpPathLabel(path: string, t: typeof translateInterface): string {
  switch (path) {
    case 'outgoing_peer_wire': return t('Outgoing')
    case 'metadata_fetch': return t('Metadata')
    case 'incoming_peer_wire': return t('Incoming')
    default: return `\u2068${path.replaceAll('_', ' ')}\u2069`
  }
}

function utpStatus(
  capabilities: NonNullable<Awaited<ReturnType<typeof api.health>>['engine']>['capabilities'] | undefined,
  t: typeof translateInterface,
  language: ReturnType<typeof useInterfaceLanguage>['language'],
) {
  const networking = capabilities?.networking
  if (!networking) return null
  const paths = networking.utp_transport_paths ?? []
  const knownPathSources: Record<string, string> = {
    outgoing_peer_wire: 'Outgoing',
    metadata_fetch: 'Metadata',
    incoming_peer_wire: 'Incoming',
  }
  const localizedPath = (source: string) => <span {...interfaceTextProps(source, language)}>{t(source)}</span>
  const labelContent: ReactNode = paths.length
    ? <>{paths.map((path, index) => (
      <Fragment key={`${path}-${index}`}>
        {index > 0 ? '+' : null}
        {Object.hasOwn(knownPathSources, path)
          ? localizedPath(knownPathSources[path])
          : <bdi dir="auto" lang="und">{path}</bdi>}
      </Fragment>
    ))}</>
    : localizedPath(networking.utp_transport ? 'Enabled' : 'Off')
  const policy = [
    networking.utp_outgoing_policy ? `${t('Outgoing')}=\u2066${networking.utp_outgoing_policy}\u2069` : null,
    networking.utp_metadata_policy ? `${t('Metadata')}=\u2066${networking.utp_metadata_policy}\u2069` : null,
    networking.utp_incoming_enabled !== undefined ? `${t('Incoming')}=${t(networking.utp_incoming_enabled ? 'On' : 'Off')}` : null,
  ].filter(Boolean).join(', ')
  const titleSource = paths.length
    ? policy ? 'Active uTP runtime paths: {paths} ({policy})' : 'Active uTP runtime paths: {paths}'
    : policy ? 'No active uTP runtime transport path ({policy})' : 'No active uTP runtime transport path'
  const titleParameters = { paths: paths.map(path => utpPathLabel(path, t)).join(', '), policy }
  const title = t(titleSource, titleParameters)
  const pathDescription = paths.map((path, index) => {
    let value: ReactNode
    switch (path) {
      case 'outgoing_peer_wire': value = localizedPath('Outgoing'); break
      case 'metadata_fetch': value = localizedPath('Metadata'); break
      case 'incoming_peer_wire': value = localizedPath('Incoming'); break
      default: value = <bdi dir="auto" lang="und">{path}</bdi>
    }
    return <Fragment key={`${path}-${index}`}>{index > 0 ? ', ' : null}{value}</Fragment>
  })
  const policyDescriptionEntries: ReactNode[] = []
  if (networking.utp_outgoing_policy) {
    policyDescriptionEntries.push(<Fragment key="outgoing">{localizedPath('Outgoing')}=<bdi dir="ltr" lang="und">{networking.utp_outgoing_policy}</bdi></Fragment>)
  }
  if (networking.utp_metadata_policy) {
    policyDescriptionEntries.push(<Fragment key="metadata">{localizedPath('Metadata')}=<bdi dir="ltr" lang="und">{networking.utp_metadata_policy}</bdi></Fragment>)
  }
  if (networking.utp_incoming_enabled !== undefined) {
    policyDescriptionEntries.push(<Fragment key="incoming">{localizedPath('Incoming')}={localizedPath(networking.utp_incoming_enabled ? 'On' : 'Off')}</Fragment>)
  }
  const policyDescription = policyDescriptionEntries.map((entry, index) => (
    <Fragment key={index}>{index > 0 ? ', ' : null}{entry}</Fragment>
  ))
  const descriptionParameters = {
    ...(paths.length ? { paths: pathDescription } : {}),
    ...(policy ? { policy: policyDescription } : {}),
  }
  return { labelContent, title, titleSource, titleParameters, descriptionParameters, enabled: networking.utp_transport === true }
}

function backendHealthLabel(
  health: Awaited<ReturnType<typeof api.health>> | undefined,
  t: typeof translateInterface,
  language: ReturnType<typeof useInterfaceLanguage>['language'],
) {
  const statusText = (status: string) => {
    const normalized = status.toLowerCase()
    const labels: Record<string, string> = {
      connected: 'Connected', connecting: 'Connecting', starting: 'Starting',
      disconnected: 'Disconnected', unavailable: 'Unavailable', error: 'Error',
    }
    if (!Object.hasOwn(labels, normalized)) return { value: status, raw: true }
    const label = labels[normalized]
    return { value: language === 'en' ? normalized : t(label), raw: false }
  }
  const makeLabel = (source: string, status: string) => {
    const renderedStatus = statusText(status)
    return {
      source,
      statusText: renderedStatus.value,
      rawStatus: renderedStatus.raw,
    }
  }
  if (health?.backend) {
    const source = health.backend.type === 'torrentng' ? 'TorrentNG client: {status}' : 'backend: {status}'
    return {
      type: health.backend.type,
      status: health.backend.status,
      connected: health.backend.status === 'connected',
      ...makeLabel(source, health.backend.status),
    }
  }
  if (health?.native_engine) {
    const status = health.ready === false ? 'starting' : 'connected'
    const source = 'TorrentNG client: {status}'
    return {
      type: 'torrentng',
      status: health.ready === false ? 'starting' : 'connected',
      connected: health.ready !== false,
      ...makeLabel(source, status),
    }
  }
  const status = health?.rtorrent
  const source = status ? 'backend: {status}' : 'Connecting…'
  return {
    type: 'backend',
    status: status ?? 'connecting',
    connected: status === 'connected',
    ...(status ? makeLabel(source, status) : { source, statusText: '', rawStatus: false }),
  }
}
const SETTINGS_SECTION_KEY = 'tng.settingsSection'
const ACTIVE_TAB_KEY = 'tng.activeTab'
const ACTIVE_TAB_TTL_MS = 8000

const preloadSettingsPanels = {
  library: () => void import('./components/StoragePanel'),
  engine: () => {
    void import('./components/EnginePanel')
    void import('./components/UserAgentPanel')
    void import('./components/CrashSafetyPanel')
    void import('./components/LogsPanel')
  },
  automation: () => {
    void import('./components/RatioGroupsPanel')
    void import('./components/WorkflowsPanel')
    void import('./components/RssRulesPanel')
  },
  security: () => void import('./components/AuthPanel'),
  support: () => {},
} satisfies Record<SettingsSection, () => void>

function preloadSettingsSection(section: SettingsSection) {
  switch (section) {
    case 'library':
      preloadSettingsPanels.library()
      break
    case 'engine':
      preloadSettingsPanels.engine()
      break
    case 'automation':
      preloadSettingsPanels.automation()
      break
    case 'security':
      preloadSettingsPanels.security()
      break
    case 'support':
      preloadSettingsPanels.support()
      break
  }
}

function preloadAllSettingsPanels() {
  ;(Object.keys(preloadSettingsPanels) as SettingsSection[]).forEach(preloadSettingsSection)
}

function loadThemeId(): string {
  try {
    const value = localStorage.getItem(THEME_STORAGE_KEY)
    return value && findPalette(value).id === value ? value : PALETTES[0].id
  } catch {
    return PALETTES[0].id
  }
}

function loadThemeMode(): ThemeMode {
  try {
    return localStorage.getItem(THEME_MODE_STORAGE_KEY) === 'light' ? 'light' : 'dark'
  } catch {
    return 'dark'
  }
}

function loadMediaInference(): MediaInferenceMode {
  let value: string | null = null
  try {
    value = localStorage.getItem(MEDIA_INFERENCE_KEY)
  } catch {
    value = null
  }
  return value === 'full' || value === 'suffix' || value === 'hints' || value === 'off' ? value : 'full'
}

function loadDetailAutoDisplay(): boolean {
  try {
    return localStorage.getItem(DETAIL_AUTO_DISPLAY_KEY) !== 'off'
  } catch {
    return true
  }
}

function loadDetailPosition(): DetailPosition {
  try {
    const value = localStorage.getItem(DETAIL_POSITION_KEY)
    return isDetailPosition(value) ? value : 'right'
  } catch {
    return 'right'
  }
}

function isSettingsSection(value: string | null): value is SettingsSection {
  return value === 'library' || value === 'engine' || value === 'automation' || value === 'security' || value === 'support'
}

function loadSettingsSection(): SettingsSection {
  try {
    const hashSection = new URLSearchParams(window.location.hash.replace(/^#/, '')).get('settings')
    if (isSettingsSection(hashSection)) return hashSection
    const stored = localStorage.getItem(SETTINGS_SECTION_KEY)
    return isSettingsSection(stored) ? stored : 'library'
  } catch {
    return 'library'
  }
}

function makeTabId() {
  try {
    return crypto.randomUUID()
  } catch {
    return `${Date.now()}-${Math.random()}`
  }
}

function readActiveOwner(): { id: string; ts: number } | null {
  try {
    const raw = localStorage.getItem(ACTIVE_TAB_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as { id?: unknown; ts?: unknown }
    return typeof parsed.id === 'string' && typeof parsed.ts === 'number'
      ? { id: parsed.id, ts: parsed.ts }
      : null
  } catch {
    return null
  }
}

function writeActiveOwner(id: string) {
  localStorage.setItem(ACTIVE_TAB_KEY, JSON.stringify({ id, ts: Date.now() }))
}

function useSingleActiveTab() {
  const [tabId] = useState(makeTabId)
  const [isActive, setIsActive] = useState(true)

  const claim = useCallback((force = false) => {
    try {
      const now = Date.now()
      const owner = readActiveOwner()
      const ownerExpired = !owner || now - owner.ts > ACTIVE_TAB_TTL_MS
      if (force || ownerExpired || owner.id === tabId) {
        writeActiveOwner(tabId)
        setIsActive(true)
      } else {
        setIsActive(false)
      }
    } catch {
      setIsActive(true)
    }
  }, [tabId])

  useEffect(() => {
    claim(false)
    const interval = window.setInterval(() => claim(false), 3000)
    function onStorage(e: StorageEvent) {
      if (e.key === ACTIVE_TAB_KEY) claim(false)
    }
    function onVisibility() {
      if (!document.hidden) claim(false)
    }
    window.addEventListener('storage', onStorage)
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      window.clearInterval(interval)
      window.removeEventListener('storage', onStorage)
      document.removeEventListener('visibilitychange', onVisibility)
      try {
        if (readActiveOwner()?.id === tabId) localStorage.removeItem(ACTIVE_TAB_KEY)
      } catch {
        // localStorage can be disabled by browser policy.
      }
    }
  }, [claim, tabId])

  return {
    isActive,
    takeOver: () => claim(true),
  }
}

export function App() {
  const { language, t, textProps } = useInterfaceLanguage()
  const utpDescriptionId = useId()
  const backendHealthDescriptionId = useId()
  const qc = useQueryClient()
  const activeTab = useSingleActiveTab()
  const [authState, setAuthState] = useState<AuthState>('checking')
  const [authMessage, setAuthMessage] = useState('')
  const [view, setView] = useState<View>('torrents')
  const [params, setParams] = useState<Omit<ListParams, 'limit' | 'offset'>>({
    sort: 'name',
    dir: 'asc',
  })
  const [pageOffset, setPageOffset] = useState(0)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [selectionAnchor, setSelectionAnchor] = useState<string | null>(null)
  const [selectedSnapshots, setSelectedSnapshots] = useState<Map<string, TorrentSummary>>(new Map())
  const [detailHash, setDetailHash] = useState<string | null>(null)
  const [liveStats, setLiveStats] = useState<LiveStats>({ upload_speed: 0, download_speed: 0 })
  const [speedHashes, setSpeedHashes] = useState<string[] | null>(null)
  const [addOpen, setAddOpen] = useState(false)
  const [moreOpen, setMoreOpen] = useState(false)
  const [findOpen, setFindOpen] = useState(false)
  const [helpOpen, setHelpOpen] = useState(false)
  const [toolbarBusy, setToolbarBusy] = useState(false)
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null)
  const [pendingDelete, setPendingDelete] = useState<{
    hashes: string[]
    torrents: TorrentSummary[]
  } | null>(null)
  const [deleteBusy, setDeleteBusy] = useState(false)
  const [propertiesHash, setPropertiesHash] = useState<string | null>(null)
  const [bulkEditOpen, setBulkEditOpen] = useState<{ hashes: string[]; playbackOnly?: boolean } | null>(null)
  const [togglingFeature, setTogglingFeature] = useState<'dht' | 'pex' | null>(null)
  const [featureError, setFeatureError] = useState<InterfaceMessage | null>(null)
  const [actionNotice, setActionNotice] = useState<{ message: InterfaceMessage; tone: 'ok' | 'error' } | null>(null)
  const [settingsSection, setSettingsSection] = useState<SettingsSection>(() => loadSettingsSection())
  const [mediaInference, setMediaInference] = useState<MediaInferenceMode>(loadMediaInference)
  const [themeId, setThemeId] = useState(loadThemeId)
  const [themeMode, setThemeMode] = useState<ThemeMode>(loadThemeMode)
  const regionalFormat = useRegionalFormat()
  const [detailAutoDisplay, setDetailAutoDisplay] = useState(loadDetailAutoDisplay)
  const [detailPosition, setDetailPosition] = useState<DetailPosition>(loadDetailPosition)
  const activeTheme = findPalette(themeId)[themeMode]

  const changeRegionalFormat = useCallback((value: string) => {
    setRegionalFormatPreference(value)
  }, [])

  const updateParams = useCallback((p: Partial<typeof params>) => {
    setPageOffset(0)
    setParams(prev => ({ ...prev, ...p }))
  }, [])

  const isAuthed = activeTab.isActive && authState === 'authenticated'
  const query = useTorrentsInfinite(params, isAuthed, pageOffset)
  const { torrents, total } = flattenPages(query.data)
  const openDeleteDialog = useCallback((torrent?: TorrentSummary) => {
    const hashes = torrent && !selected.has(torrent.hash) ? [torrent.hash] : [...selected]
    if (hashes.length === 0 && torrent) hashes.push(torrent.hash)
    const records = new Map(selectedSnapshots)
    for (const current of torrents) records.set(current.hash, current)
    if (torrent) records.set(torrent.hash, torrent)
    setPendingDelete({
      hashes,
      torrents: hashes.flatMap(hash => {
        const record = records.get(hash)
        return record ? [record] : []
      }),
    })
  }, [selected, selectedSnapshots, torrents])
  useEffect(() => {
    const currentByHash = new Map(torrents.map(torrent => [torrent.hash, torrent]))
    setSelectedSnapshots(previous => {
      const next = new Map<string, TorrentSummary>()
      for (const hash of selected) {
        const snapshot = currentByHash.get(hash) ?? previous.get(hash)
        if (snapshot) next.set(hash, snapshot)
      }
      if (next.size === previous.size && [...next].every(([hash, torrent]) => previous.get(hash) === torrent)) {
        return previous
      }
      return next
    })
  }, [selected, torrents])
  const { data: health } = useHealth(activeTab.isActive && authState === 'authenticated')
  const healthUtp = utpStatus(health?.engine?.capabilities, t, language)
  const backendHealth = backendHealthLabel(health, t, language)
  const { data: storage } = useQuery({
    queryKey: ['storage', 'status-bar'],
    queryFn: api.storage,
    enabled: isAuthed,
    refetchInterval: 10_000,
  })
  const { data: transferInfo } = useQuery({
    queryKey: ['transfer-info', 'status-bar'],
    queryFn: api.transferInfo,
    enabled: isAuthed,
    // Live speeds normally arrive via the WebSocket `stats` event; this is
    // a slow safety net for when the socket is unavailable.
    refetchInterval: 15_000,
  })

  const handleStats = useCallback((stats: LiveStats) => setLiveStats(stats), [])
  useWebSocket(handleStats, isAuthed)

  useEffect(() => {
    applyTheme(themeId, themeMode)
    try {
      localStorage.setItem(THEME_STORAGE_KEY, themeId)
      localStorage.setItem(THEME_MODE_STORAGE_KEY, themeMode)
    } catch {
      // Theme selection still applies for this tab.
    }
  }, [themeId, themeMode])

  useEffect(() => {
    if (!transferInfo) return
    setLiveStats(prev => ({
      ...prev,
      download_speed: transferInfo.dl_info_speed ?? 0,
      upload_speed: transferInfo.up_info_speed ?? 0,
      download_total: transferInfo.dl_info_data ?? prev.download_total,
      upload_total: transferInfo.up_info_data ?? prev.upload_total,
    }))
  }, [transferInfo])

  useEffect(() => {
    if (!featureError) return
    const timer = window.setTimeout(() => setFeatureError(null), 5000)
    return () => window.clearTimeout(timer)
  }, [featureError])

  useEffect(() => {
    if (!actionNotice) return
    const timer = window.setTimeout(() => setActionNotice(null), actionNotice.tone === 'error' ? 6000 : 3000)
    return () => window.clearTimeout(timer)
  }, [actionNotice])

  useEffect(() => {
    if (!activeTab.isActive) return
    let cancelled = false
    api.auth.check()
      .then(() => {
        if (!cancelled) setAuthState('authenticated')
      })
      .catch((err) => {
        if (cancelled) return
        setAuthState('unauthenticated')
        if (err instanceof AuthError) {
          storeReviews([])
          forgetReceipt()
        } else {
          setAuthMessage(translateInterface("Could not reach the API."))
        }
      })
    return () => { cancelled = true }
  }, [activeTab.isActive])

  useEffect(() => {
    try {
      localStorage.setItem(SETTINGS_SECTION_KEY, settingsSection)
      if (view === 'settings') {
        const nextHash = `settings=${settingsSection}`
        if (window.location.hash.replace(/^#/, '') !== nextHash) {
          history.replaceState(null, '', `#${nextHash}`)
        }
      }
    } catch {
      // Section still applies in this tab.
    }
  }, [settingsSection, view])

  useEffect(() => {
    function onHashChange() {
      const section = new URLSearchParams(window.location.hash.replace(/^#/, '')).get('settings')
      if (isSettingsSection(section)) {
        setSettingsSection(section)
        setView('settings')
      }
    }
    window.addEventListener('hashchange', onHashChange)
    return () => window.removeEventListener('hashchange', onHashChange)
  }, [])

  useEffect(() => {
    if (activeTab.isActive) return
    qc.clear()
    setLiveStats({ upload_speed: 0, download_speed: 0 })
  }, [activeTab.isActive, qc])

  useEffect(() => {
    if (query.error instanceof AuthError) {
      storeReviews([])
      forgetReceipt()
      setAuthState('unauthenticated')
      clearSelection()
      setDetailHash(null)
    }
  }, [query.error])

  useEffect(() => {
    if (authState !== 'authenticated' || !activeTab.isActive) return
    const win = window as typeof window & { requestIdleCallback?: (callback: () => void, options?: { timeout: number }) => number; cancelIdleCallback?: (id: number) => void }
    if (win.requestIdleCallback) {
      const id = win.requestIdleCallback(preloadAllSettingsPanels, { timeout: 5000 })
      return () => win.cancelIdleCallback?.(id)
    }
    const id = window.setTimeout(preloadAllSettingsPanels, 2500)
    return () => window.clearTimeout(id)
  }, [activeTab.isActive, authState])

  // Keyboard shortcuts
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (!isAuthed || e.defaultPrevented || e.isComposing || findOpen) return
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k' && !e.altKey && !e.shiftKey
        && !document.querySelector('[aria-modal="true"]')) {
        e.preventDefault()
        setContextMenu(null)
        setFindOpen(true)
        return
      }
      if (e.key === 'Escape') {
        if (contextMenu) { setContextMenu(null); return }
        if (helpOpen) { setHelpOpen(false); return }
        if (pendingDelete) {
          if (!deleteBusy) setPendingDelete(null)
          return
        }
        if (bulkEditOpen) { setBulkEditOpen(null); return }
        if (propertiesHash) { setPropertiesHash(null); return }
        if (addOpen || speedHashes) return
        if (detailHash) { setDetailHash(null); return }
        if (selected.size > 0) { clearSelection(); return }
      }
      if (document.querySelector('[aria-modal="true"]')) return
      const inEditable = isEditableTarget(e.target)
      if (e.key === '?' && !inEditable) {
        setHelpOpen(true)
        return
      }
      // 'a' key to open add dialog when not in an input
      if (e.key === 'a' && !inEditable && !e.ctrlKey && !e.metaKey) {
        setAddOpen(true)
        return
      }
      if ((e.key === 'Delete' || e.key === 'Backspace') && !inEditable && selected.size > 0
        && !contextMenu && !helpOpen && !pendingDelete && !bulkEditOpen && !propertiesHash && !addOpen && !speedHashes) {
        e.preventDefault()
        openDeleteDialog()
        return
      }
      if (e.key === 'a' && (e.ctrlKey || e.metaKey) && !inEditable) {
        e.preventDefault()
        handleSelectAll(torrents.map(t => t.hash))
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [findOpen, isAuthed, speedHashes, addOpen, bulkEditOpen, contextMenu, deleteBusy, detailHash, helpOpen, openDeleteDialog, pendingDelete, propertiesHash, selected, torrents])

  function goToTrackerTorrents(tracker: string) {
    setPageOffset(0)
    setParams(prev => ({ ...prev, tracker }))
    clearSelection()
    setView('torrents')
  }

  function applySavedView(next: typeof params) {
    setPageOffset(0)
    setParams({
      sort: 'name',
      dir: 'asc',
      ...next,
    })
    clearSelection()
  }

  function handleSelect(hash: string, mode: SelectionMode = 'toggle', fromCheckbox = false) {
    const targetIndex = torrents.findIndex(item => item.hash === hash)
    const anchorIndex = selectionAnchor ? torrents.findIndex(item => item.hash === selectionAnchor) : -1
    const hasRangeAnchor = targetIndex >= 0 && anchorIndex >= 0
    const rangeHashes = hasRangeAnchor
      ? torrents.slice(Math.min(targetIndex, anchorIndex), Math.max(targetIndex, anchorIndex) + 1).map(item => item.hash)
      : [hash]
    const nextHashes = mode === 'replace'
      ? [hash]
      : mode === 'toggle'
        ? selected.has(hash) ? [...selected].filter(item => item !== hash) : [...selected, hash]
        : mode === 'range'
          ? rangeHashes
          : [...selected, ...rangeHashes.filter(item => !selected.has(item))]
    const nextSelected = new Set(nextHashes)
    const wasSelected = selected.has(hash)

    setSelectedSnapshots(previous => {
      const next = mode === 'replace' || mode === 'range' ? new Map<string, TorrentSummary>() : new Map(previous)
      if (mode === 'toggle' && wasSelected) {
        next.delete(hash)
      } else {
        const hashesToAdd = mode === 'range' || mode === 'range-add' ? rangeHashes : [hash]
        hashesToAdd.forEach(item => {
          const record = torrents.find(torrentItem => torrentItem.hash === item)
          if (record) next.set(item, record)
        })
      }
      return next
    })
    setSelected(nextSelected)

    if (mode === 'range' || mode === 'range-add') {
      if (!selectionAnchor || !hasRangeAnchor) setSelectionAnchor(hash)
    } else {
      setSelectionAnchor(hash)
    }

    const hideMobileDetailForBulkSelection = fromCheckbox
      && typeof window !== 'undefined'
      && window.innerWidth <= 720
    setDetailHash(current => {
      if (hideMobileDetailForBulkSelection) return null
      const shouldOpen = detailAutoDisplay || Boolean(current)
      if (!shouldOpen || nextSelected.size === 0) return null
      return current && nextSelected.has(current) ? current : [...nextSelected][0]
    })
  }

  function handleSelectAll(hashes: string[], records?: Map<string, TorrentSummary>) {
    const selectedHashes = new Set(hashes)
    const currentByHash = new Map(torrents.map(torrent => [torrent.hash, torrent]))
    setSelectedSnapshots(previous => {
      const next = new Map<string, TorrentSummary>()
      for (const hash of hashes) {
        const snapshot = records?.get(hash) ?? currentByHash.get(hash) ?? previous.get(hash)
        if (snapshot) next.set(hash, snapshot)
      }
      return next
    })
    setSelected(selectedHashes)
    setSelectionAnchor(hashes[hashes.length - 1] ?? null)
    setDetailHash(current => {
      const shouldOpen = detailAutoDisplay || Boolean(current)
      if (!shouldOpen || hashes.length === 0) return null
      return current && selectedHashes.has(current) ? current : hashes[0]
    })
  }

  const [selectingAllMatching, setSelectingAllMatching] = useState(false)

  async function handleSelectAllMatching() {
    setSelectingAllMatching(true)
    try {
      const selectedHashes = new Set<string>()
      const selectedRecords = new Map<string, TorrentSummary>()
      const pageSize = 5000
      let offset = 0
      let snapshot: number | undefined
      let matchingTotal = total

      // The API deliberately caps each response. Walk the immutable snapshot
      // so a mutation during a large select-all cannot skip or duplicate rows.
      do {
        const page = await api.torrents.list({
          ...params,
          limit: pageSize,
          offset,
          snapshot,
        })
        matchingTotal = page.total
        snapshot = page.snapshot
        page.torrents.forEach(torrent => {
          selectedHashes.add(torrent.hash)
          selectedRecords.set(torrent.hash, torrent)
        })
        if (page.torrents.length === 0) break
        offset += page.torrents.length
      } while (offset < matchingTotal)

      if (selectedHashes.size !== matchingTotal) throw new Error('incomplete selection')
      handleSelectAll([...selectedHashes], selectedRecords)
    } catch {
      setActionNotice({ message: { source: 'Failed to select all matching torrents' }, tone: 'error' })
    } finally {
      setSelectingAllMatching(false)
    }
  }

  function updateDetailAutoDisplay(enabled: boolean) {
    try {
      localStorage.setItem(DETAIL_AUTO_DISPLAY_KEY, enabled ? 'on' : 'off')
    } catch {
      // The current tab still honors the setting.
    }
    setDetailAutoDisplay(enabled)
  }

  function updateDetailPosition(position: DetailPosition) {
    try {
      localStorage.setItem(DETAIL_POSITION_KEY, position)
    } catch {
      // The current tab still honors the setting.
    }
    setDetailPosition(position)
  }

  function clearSelection() {
    const wasMultiSelect = selected.size > 1
    setSelected(new Set())
    setSelectionAnchor(null)
    setSelectedSnapshots(new Map())
    if (wasMultiSelect) setDetailHash(null)
  }

  function handleSort(sortKey: string) {
    setPageOffset(0)
    setParams(prev => ({
      ...prev,
      sort: sortKey,
      dir: prev.sort === sortKey ? (prev.dir === 'asc' ? 'desc' : 'asc') : 'asc',
    }))
  }

  const detailTorrent: TorrentSummary | undefined =
    detailHash ? torrents.find(t => t.hash === detailHash) : undefined
  const propertiesTorrent: TorrentSummary | undefined =
    propertiesHash ? torrents.find(t => t.hash === propertiesHash) : undefined
  const deleting = new Set(pendingDelete?.hashes ?? [])
  const selectedDetailTorrents = [...selected]
    .map(hash => selectedSnapshots.get(hash) ?? torrents.find(torrent => torrent.hash === hash))
    .filter((torrent): torrent is TorrentSummary => Boolean(torrent))

  async function runBulk(action: 'start' | 'stop' | 'recheck' | 'reannounce') {
    const hashes = [...selected]
    if (hashes.length === 0) return
    const actionLabel = t(({ start: 'Start', stop: 'Pause', recheck: 'Recheck', reannounce: 'Reannounce' } as const)[action])
    setToolbarBusy(true)
    setActionNotice(null)
    try {
      await api.bulk(action, hashes, false)
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      setActionNotice({
        message: {
          source: hashes.length === 1 ? '{action} queued for {count} torrent' : '{action} queued for {count} torrents',
          parameters: { action: actionLabel, count: formatRegionalNumber(hashes.length) },
        },
        tone: 'ok',
      })
    } catch {
      setActionNotice({ message: { source: 'Could not perform the requested action on the selected torrents.' }, tone: 'error' })
    } finally {
      setToolbarBusy(false)
    }
  }

  async function toggleSequential(hashes: string[]) {
    if (hashes.length === 0) return
    if (hashes.length > 1) {
      setBulkEditOpen({ hashes, playbackOnly: true })
      return
    }
    setToolbarBusy(true)
    setActionNotice(null)
    try {
      await api.torrents.setSequential(hashes)
      qc.invalidateQueries({ queryKey: ['torrent-limits', hashes[0]] })
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      setActionNotice({
        message: {
          source: hashes.length === 1 ? 'Sequential toggled for {count} torrent' : 'Sequential toggled for {count} torrents',
          parameters: { count: formatRegionalNumber(hashes.length) },
        },
        tone: 'ok',
      })
    } catch {
      setActionNotice({ message: { source: 'Failed to toggle sequential download' }, tone: 'error' })
    } finally {
      setToolbarBusy(false)
    }
  }

  async function toggleSessionFeature(feature: 'dht' | 'pex') {
    const current = liveStats[feature]
    if ((current !== 'on' && current !== 'off') || togglingFeature) return
    const enabled = current !== 'on'
    setTogglingFeature(feature)
    setFeatureError(null)
    try {
      const result = await api.session.setFeatures({ [feature]: enabled })
      const refreshed = await api.session.getFeatures().catch(() => result)
      const applied = refreshed[feature] ?? result[feature] ?? enabled
      setLiveStats(prev => ({ ...prev, [feature]: applied ? 'on' : 'off' }))
      qc.invalidateQueries({ queryKey: ['engine'] })
    } catch {
      setFeatureError({ source: 'Failed to toggle {feature}', parameters: { feature: feature.toUpperCase() } })
    } finally {
      setTogglingFeature(null)
    }
  }

  async function runTorrent(torrent: TorrentSummary, action: 'start' | 'stop' | 'recheck' | 'reannounce') {
    const actionLabel = t(({ start: 'Start', stop: 'Pause', recheck: 'Recheck', reannounce: 'Reannounce' } as const)[action])
    const actions = {
      start: api.torrents.start,
      stop: api.torrents.stop,
      recheck: api.torrents.recheck,
      reannounce: api.torrents.reannounce,
    }
    setActionNotice(null)
    try {
      await actions[action](torrent.hash)
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      setActionNotice({ message: { source: '{action} queued', parameters: { action: actionLabel } }, tone: 'ok' })
    } catch {
      setActionNotice({ message: { source: 'Failed to {action} torrent', parameters: { action: actionLabel.toLowerCase() } }, tone: 'error' })
    }
  }

  async function deleteTorrents(pending: { hashes: string[]; torrents: TorrentSummary[] }, deleteFiles: boolean) {
    const hashes = [...new Set(pending.hashes)]
    if (hashes.length === 0) return
    setDeleteBusy(true)
    setActionNotice(null)
    const outcomes: Array<{ hash: string; payloadDeleted: boolean } | null> = Array(hashes.length).fill(null)
    const failures: string[] = []
    let nextIndex = 0
    const worker = async () => {
      while (nextIndex < hashes.length) {
        const index = nextIndex++
        const hash = hashes[index]
        try {
          const removal = await api.torrents.remove(hash, deleteFiles)
          outcomes[index] = { hash, payloadDeleted: removal.payloadDeleted }
        } catch {
          failures.push(hash)
        }
      }
    }

    try {
      await Promise.all(Array.from({ length: Math.min(16, hashes.length) }, () => worker()))
      const removed = outcomes.flatMap(outcome => outcome ? [outcome] : [])
      const removedHashes = new Set(removed.map(outcome => outcome.hash))
      if (removedHashes.size > 0) {
        setSelected(previous => {
          const next = new Set(previous)
          for (const hash of removedHashes) next.delete(hash)
          return next
        })
        setSelectedSnapshots(previous => {
          const next = new Map(previous)
          for (const hash of removedHashes) next.delete(hash)
          return next
        })
        setSelectionAnchor(current => current && removedHashes.has(current) ? null : current)
        setDetailHash(current => current && removedHashes.has(current) ? null : current)
        qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      }

      if (failures.length === 0) {
        setPendingDelete(null)
        const payloadsDeleted = removed.filter(outcome => outcome.payloadDeleted).length
        setActionNotice({
          message: {
            source: deleteFiles && payloadsDeleted === removed.length
              ? (hashes.length === 1 ? 'Torrent and files deleted' : 'Selected torrents and files deleted')
              : (hashes.length === 1 ? 'Torrent removed' : 'Selected torrents removed'),
          },
          tone: 'ok',
        })
      } else {
        setPendingDelete({
          hashes: failures,
          torrents: pending.torrents.filter(torrent => failures.includes(torrent.hash)),
        })
        setActionNotice({ message: { source: 'Some selected torrents could not be removed' }, tone: 'error' })
      }
    } finally {
      setDeleteBusy(false)
    }
  }

  async function handleLogin(username: string, password: string) {
    setAuthMessage('')
    await api.auth.login(username, password)
    setAuthState('authenticated')
    clearSelection()
    setDetailHash(null)
    await qc.invalidateQueries()
  }

  async function handleLogout() {
    storeReviews([])
    forgetReceipt()
    await api.auth.logout()
    setAuthState('unauthenticated')
    clearSelection()
    setDetailHash(null)
    setLiveStats({ upload_speed: 0, download_speed: 0 })
    qc.clear()
  }

  function updateMediaInference(mode: MediaInferenceMode) {
    try {
      localStorage.setItem(MEDIA_INFERENCE_KEY, mode)
    } catch {
      // Ignore storage failures; the setting still applies for this tab.
    }
    setMediaInference(mode)
  }

  if (!activeTab.isActive) {
    return <StandbyScreen onTakeOver={activeTab.takeOver} />
  }

  if (authState === 'checking') {
    return (
      <div className="tng-card tng-standby-card" role="status" aria-live="polite" style={{
        minHeight: '100vh', background: 'var(--bg)', color: 'var(--faint)',
        display: 'grid', placeItems: 'center', fontSize: 13, padding: 24,
      }}>
        <div style={{
          display: 'grid', gap: 10, justifyItems: 'center',
          border: '1px solid var(--border)', borderRadius: 8,
          background: 'var(--panel)', padding: '18px 22px',
        }}>
          <span aria-hidden="true" style={{
            width: 22, height: 22, borderRadius: '50%',
            border: '2px solid var(--border-strong)', borderTopColor: 'var(--accent)',
            animation: 'tng-spin 800ms linear infinite',
          }} />
          <span><LocalizedText source="Checking session..." /></span>
        </div>
      </div>
    )
  }

  if (authState === 'unauthenticated') {
    return <LoginScreen message={authMessage} onLogin={handleLogin} />
  }

  return (
    <div className="tng-shell" data-more={moreOpen} style={{
      display: 'flex', flexDirection: 'column', height: '100vh', width: '100vw',
      overflow: 'hidden', background: 'var(--bg)', color: 'var(--text)',
    }}>
      <a className="tng-skip-link" href="#tng-main-content"><LocalizedText source="Skip to main content" /></a>
      {/* Topbar */}
      <header className="tng-topbar" style={{
        height: 44, background: 'var(--bg)', borderBottom: '1px solid var(--border)',
        display: 'flex', alignItems: 'center', padding: '0 16px', gap: 12, flexShrink: 0,
        minWidth: 0, overflowX: 'auto', overflowY: 'hidden', scrollbarWidth: 'thin',
      }}>
        <h1 style={{
          fontWeight: 800, fontSize: 15, color: 'var(--text)', flex: '0 0 auto',
          display: 'inline-flex', alignItems: 'center', gap: 7, margin: 0,
        }}>
          <span aria-hidden="true" style={{
            width: 9, height: 9, borderRadius: 3,
            background: 'linear-gradient(135deg, var(--accent), var(--success))',
            boxShadow: '0 0 14px color-mix(in srgb, var(--accent) 48%, transparent)',
          }} />
          TorrentNG</h1>

        <nav aria-label={t('Primary navigation')} {...textProps('Primary navigation')} style={{ display: 'flex', gap: 4, marginInlineStart: 4, flex: '0 0 auto' }}>
          {(['torrents', 'settings'] as View[]).map(v => (
            <button
              key={v}
              type="button"
              onPointerEnter={() => { if (v === 'settings') preloadSettingsSection(settingsSection) }}
              onFocus={() => { if (v === 'settings') preloadSettingsSection(settingsSection) }}
              onClick={() => {
                if (v === 'settings') preloadSettingsSection(settingsSection)
                setView(v)
              }}
              aria-current={view === v ? 'page' : undefined}
              aria-label={t(v === 'torrents' ? 'Torrents' : 'Settings')}
              {...textProps(v === 'torrents' ? 'Torrents' : 'Settings')}
              style={{
              background: view === v ? 'var(--accent-soft)' : 'transparent',
              border: '1px solid ' + (view === v ? 'var(--accent)' : 'transparent'),
              borderRadius: 5, color: view === v ? 'var(--accent-text)' : 'var(--faint)',
              padding: '2px 10px', fontSize: 12, cursor: 'pointer', textTransform: 'capitalize',
              whiteSpace: 'nowrap', flex: '0 0 auto', display: 'inline-flex', alignItems: 'center', gap: 6,
              fontWeight: view === v ? 800 : 600,
            }}>
              <span aria-hidden="true" style={{ color: view === v ? 'var(--accent-text)' : 'var(--accent)' }}>{v === 'torrents' ? '▤' : '⚙'}</span>
              {t(v === 'torrents' ? 'Torrents' : 'Settings')}
            </button>
          ))}
        </nav>
        <button type="button" className="tng-picker-open tng-quick" aria-keyshortcuts="Control+k Meta+k"
          onClick={() => setFindOpen(true)} title={t('Find a torrent or action') + ' (Ctrl/⌘ K)'}>
          <span className="tng-find-symbol" aria-hidden="true">⌕</span><span className="tng-find-title">{t('Search')}</span> <kbd aria-hidden="true">Ctrl/⌘ K</kbd>
        </button>
        <button type="button" className="tng-more tng-picker-open" aria-expanded={moreOpen}
          aria-label={t('More controls')} onClick={() => setMoreOpen(!moreOpen)}>•••</button>

        {view === 'torrents' && (
          <span className="tng-topbar-pill" data-tone="neutral" role="status" aria-label={t(total === 1 ? '{count} torrent' : '{count} torrents', { count: total.toLocaleString(getRegionalLocale()) })} {...textProps(total === 1 ? '{count} torrent' : '{count} torrents')} style={{
            color: 'var(--muted)', background: 'var(--surface)', border: '1px solid var(--border)',
            borderRadius: 999, padding: '2px 8px', fontSize: 11, fontWeight: 700,
            whiteSpace: 'nowrap', flex: '0 0 auto',
          }}>
            {t(total === 1 ? '{count} torrent' : '{count} torrents', { count: total.toLocaleString(getRegionalLocale()) })}
          </span>
        )}
        {selected.size > 0 && view === 'torrents' && (
          <span className="tng-topbar-pill" data-tone="accent" role="status" aria-label={t(selectedTorrentCountSource(selected.size), { count: selected.size.toLocaleString(getRegionalLocale()) })} {...textProps(selectedTorrentCountSource(selected.size))} style={{
            color: 'var(--accent-text)', background: 'var(--accent-soft)', border: '1px solid var(--accent)',
            borderRadius: 999, padding: '2px 8px', fontSize: 11, fontWeight: 800,
            whiteSpace: 'nowrap', flex: '0 0 auto',
          }}>
            {t(selectedTorrentCountSource(selected.size), { count: selected.size.toLocaleString(getRegionalLocale()) })}
          </span>
        )}
        <button type="button" onClick={() => setHelpOpen(true)} title={t('Help and links')} {...textProps('Help and links')} style={{
          background: 'transparent', border: '1px solid var(--border-strong)', borderRadius: 5,
          color: 'var(--muted)', padding: '3px 10px', fontSize: 12, cursor: 'pointer',
          whiteSpace: 'nowrap', flex: '0 0 auto',
        }}>{t('Help')}</button>

        <span className="tng-topbar-pill" data-tone={backendHealth.connected ? 'ok' : 'error'} role="status" aria-label={t('Backend')} aria-describedby={backendHealthDescriptionId} title={t('Selected backend connection state')} {...textProps(backendHealth.source)} style={{
          fontSize: 11, color: backendHealth.connected ? 'var(--success)' : 'var(--danger)',
          display: 'flex', alignItems: 'center', gap: 5, padding: '2px 7px',
          border: '1px solid ' + (backendHealth.connected ? 'color-mix(in srgb, var(--success) 42%, var(--border))' : 'color-mix(in srgb, var(--danger) 42%, var(--border))'),
          borderRadius: 999,
          background: backendHealth.connected ? 'color-mix(in srgb, var(--success) 9%, transparent)' : 'color-mix(in srgb, var(--danger) 9%, transparent)',
        }}>
          <span aria-hidden="true" style={{
            width: 6, height: 6, borderRadius: '50%',
            background: backendHealth.connected ? 'var(--success)' : 'var(--danger)',
            display: 'inline-block',
          }} />
          <LocalizedText
            source={backendHealth.source}
            parameters={{ status: backendHealth.statusText }}
            undParameters={backendHealth.rawStatus ? ['status'] : []}
          />
        </span>
        <span id={backendHealthDescriptionId} className="tng-visually-hidden">
          <LocalizedText
            source={backendHealth.source}
            parameters={backendHealth.statusText ? { status: backendHealth.statusText } : undefined}
            undParameters={backendHealth.rawStatus ? ['status'] : []}
          />
        </span>

        {healthUtp && (
          <span className="tng-topbar-pill" data-tone={healthUtp.enabled ? 'ok' : 'neutral'} role="status" aria-label={t('uTP status: {status}', { status: t(healthUtp.enabled ? 'On' : 'Off') })} aria-describedby={utpDescriptionId} title={healthUtp.title} {...textProps(healthUtp.titleSource)} style={{
            fontSize: 11,
            color: healthUtp.enabled ? 'var(--success)' : 'var(--muted)',
            display: 'flex', alignItems: 'center', gap: 5, padding: '2px 7px',
            border: '1px solid ' + (healthUtp.enabled ? 'color-mix(in srgb, var(--success) 42%, var(--border))' : 'var(--border)'),
            borderRadius: 999,
            background: healthUtp.enabled ? 'color-mix(in srgb, var(--success) 9%, transparent)' : 'var(--surface)',
          }}>
            <span aria-hidden="true">uTP </span><span>{healthUtp.labelContent}</span>
          </span>
        )}
        {healthUtp && (
          <span id={utpDescriptionId} className="tng-visually-hidden">
            <LocalizedRichText source={healthUtp.titleSource} parameters={healthUtp.descriptionParameters} />
          </span>
        )}

        <span className="tng-topbar-spacer" style={{ flex: '1 0 12px' }} />
        <div className="tng-theme-controls" style={{ display: 'flex', alignItems: 'center', gap: 6, flex: '0 0 auto' }}>
          <span
            className="tng-theme-swatch"
            title={t('Theme: {palette} ({mode})', { palette: t(findPalette(themeId).label), mode: t(themeMode === 'dark' ? 'Dark' : 'Light') })}
            {...textProps('Theme: {palette} ({mode})')}
            aria-hidden="true"
            style={{
              ['--swatch-bg' as string]: activeTheme.bg,
              ['--swatch-panel' as string]: activeTheme.panel,
              ['--swatch-surface' as string]: activeTheme.surface,
              ['--swatch-accent' as string]: activeTheme.accent,
            }}
          >
            <span />
            <span />
            <span />
          </span>
          <select
            aria-label={t('Theme palette')}
            {...textProps('Theme palette')}
            value={themeId}
            onChange={e => setThemeId(e.target.value)}
            style={themeSelectStyle}
          >
            {PALETTES.map(palette => (
              <option key={palette.id} value={palette.id}>{palette.label}</option>
            ))}
          </select>
          <button
            type="button"
            onClick={() => setThemeMode(mode => mode === 'dark' ? 'light' : 'dark')}
            title={t('Toggle light/dark theme')}
            {...textProps('Toggle light/dark theme')}
            aria-pressed={themeMode === 'dark'}
            style={themeButtonStyle}
          >
            <span {...textProps(themeMode === 'dark' ? 'Dark' : 'Light')}>{t(themeMode === 'dark' ? 'Dark' : 'Light')}</span>
          </button>
        </div>
        <button type="button" onClick={handleLogout} title={t('Log out')} {...textProps('Log out')} style={{
          background: 'transparent', border: '1px solid var(--border-strong)', borderRadius: 5,
          color: 'var(--muted)', padding: '3px 10px', fontSize: 12, cursor: 'pointer',
          whiteSpace: 'nowrap', flex: '0 0 auto',
        }}>{t('Log out')}</button>
      </header>

      {view === 'torrents' && (
        <nav className="tng-list-controls" aria-label={t('Torrent list filters and actions')} {...textProps('Torrent list filters and actions')}>
          <FilterBar params={params} onChange={updateParams} />
          <SavedViewsBar params={params} onApply={applySavedView} />
          {health?.backend && ['rtorrent', 'qbittorrent', 'transmission', 'deluge'].includes(health.backend.type) && <BridgeRecovery />}
          <TorrentToolbar
            onSpeed={health?.native_engine ? () => setSpeedHashes([...selected]) : undefined}
            selectedCount={selected.size}
            onAdd={() => setAddOpen(true)}
            onStart={() => runBulk('start')}
            onStop={() => runBulk('stop')}
            onRecheck={() => runBulk('recheck')}
            onReannounce={() => runBulk('reannounce')}
            onProperties={() => setPropertiesHash([...selected][0] ?? null)}
            onEditSelected={() => setBulkEditOpen({ hashes: [...selected] })}
            onSequential={() => toggleSequential([...selected])}
            onClearSelection={clearSelection}
            onHelp={() => setHelpOpen(true)}
            busy={toolbarBusy}
          />
        </nav>
      )}
      {/* Main content */}
      <StorageFollowup active={isAuthed} />
      <main id="tng-main-content" className="tng-main" tabIndex={-1} style={{ flex: 1, minWidth: 0, display: 'flex', overflow: 'hidden' }}>
        {view === 'settings' && (
          <SettingsView
            section={settingsSection}
            onSection={setSettingsSection}
            mediaInference={mediaInference}
            onMediaInference={updateMediaInference}
            themeId={themeId}
            themeMode={themeMode}
            onTheme={setThemeId}
            onThemeMode={setThemeMode}
            regionalFormat={regionalFormat}
            onRegionalFormat={changeRegionalFormat}
            native={Boolean(health?.native_engine)} onSelectTracker={goToTrackerTorrents}
          />
        )}

        {view === 'torrents' && (
          <>
          <TorrentSidebar
            params={params}
            total={total}
            mediaInference={mediaInference}
            onChange={updateParams}
            onApply={applySavedView}
          />
            <div className="tng-torrent-workspace" data-detail-position={detailPosition}>
              <div className="tng-torrent-table-pane">
              {query.isError && (
                <div role="alert" aria-live="assertive" style={{
                  padding: 24, color: 'var(--danger)', textAlign: 'center',
                  display: 'grid', placeItems: 'center', gap: 10,
                }}>
                  <div style={{
                    border: '1px solid color-mix(in srgb, var(--danger) 45%, var(--border))',
                    background: 'color-mix(in srgb, var(--danger) 9%, var(--surface))',
                    borderRadius: 8, padding: '16px 18px', display: 'grid', gap: 8, minWidth: 280,
                  }}>
                    <span {...textProps('Failed to connect to TorrentNG API.')} style={{ fontWeight: 800 }}>{t('Failed to connect to TorrentNG API.')}</span>
                    <span {...textProps('The table will refresh when the API responds again.')} style={{ color: 'var(--faint)', fontSize: 12 }}>{t('The table will refresh when the API responds again.')}</span>
                  </div>
                  <button type="button" onClick={() => query.refetch()} style={{
                    background: 'var(--surface-2)', border: '1px solid var(--border-strong)',
                    borderRadius: 5, color: 'var(--muted)', padding: '5px 10px', fontSize: 12,
                    cursor: 'pointer',
                  }} {...textProps('Retry')}>{t('Retry')}</button>
                </div>
              )}
              {query.isLoading && !query.data && (
                <div role="status" aria-live="polite" aria-label={t('Loading torrents')} {...textProps('Loading torrents')} style={{
                  padding: 24, color: 'var(--faint)', display: 'grid', gap: 10,
                  alignContent: 'start',
                }}>
                  {Array.from({ length: 8 }, (_, index) => (
                    <div key={index} style={{
                      border: '1px solid var(--border)', borderRadius: 7, background: 'var(--surface)',
                      padding: '10px 12px', display: 'grid', gap: 8,
                    }}>
                      <span className="tng-skeleton" style={{ width: index % 2 ? '44%' : '62%', height: 12 }} />
                      <span className="tng-skeleton" style={{ width: index % 3 ? '72%' : '38%', height: 8 }} />
                    </div>
                  ))}
                </div>
              )}
              {query.data && (
                <TorrentTable
                  onClearFilters={() => applySavedView({})}
                  onAdd={() => setAddOpen(true)}
                  torrents={torrents}
                  total={total}
                  selected={selected}
                  params={params}
                  onSelect={handleSelect}
                  onSelectAll={handleSelectAll}
                  onSelectAllMatching={handleSelectAllMatching}
                  isSelectingAllMatching={selectingAllMatching}
                  onDetail={setDetailHash}
                  onContextMenu={(torrent, x, y) => {
                    setContextMenu({ torrent, x, y })
                    if (selected.has(torrent.hash)) {
                      if (detailAutoDisplay) setDetailHash(torrent.hash)
                    } else {
                      handleSelect(torrent.hash, 'replace')
                    }
                  }}
                  onSort={handleSort}
                  onLoadMore={() => query.fetchNextPage()}
                  onJumpTo={offset => {
                    setPageOffset(Math.max(0, Math.min(Math.floor(offset), Math.max(0, total - 1))))
                  }}
                  pageOffset={pageOffset}
                  hasMore={query.hasNextPage ?? false}
                  isFetchingMore={query.isFetchingNextPage}
                  detailHash={selected.size > 1 ? null : detailHash}
                  mediaInference={mediaInference}
                />
              )}
              </div>

            {detailHash && selected.size > 1 ? (
              <TorrentSelectionPanel
                torrents={selectedDetailTorrents}
                selectedCount={selected.size}
                position={detailPosition}
                onPositionChange={updateDetailPosition}
                onClose={() => setDetailHash(null)}
                onStart={() => runBulk('start')}
                onStop={() => runBulk('stop')}
                onRecheck={() => runBulk('recheck')}
                onReannounce={() => runBulk('reannounce')}
                onEdit={() => setBulkEditOpen({ hashes: [...selected] })}
                onSequential={() => toggleSequential([...selected])}
                onClearSelection={clearSelection}
                busy={toolbarBusy}
              />
            ) : detailTorrent && (
              <TorrentDetail
                torrent={detailTorrent}
                onClose={() => setDetailHash(null)}
                autoDisplay={detailAutoDisplay}
                onAutoDisplayChange={updateDetailAutoDisplay}
                position={detailPosition}
                onPositionChange={updateDetailPosition}
              />
            )}
            </div>
          </>
        )}
      </main>

      <StatusBar
        loaded={torrents.length}
        total={total}
        selected={selected.size}
        stats={liveStats}
        backendType={backendHealth.type}
        backendStatus={backendHealth.status}
        cached={health?.cached_torrents}
        storage={storage?.roots?.[0]}
        utpLabel={healthUtp?.labelContent}
        utpTitle={healthUtp?.title}
        utpDescription={healthUtp
          ? <LocalizedRichText source={healthUtp.titleSource} parameters={healthUtp.descriptionParameters} />
          : undefined}
        utpEnabled={healthUtp?.enabled}
        togglingFeature={togglingFeature}
        featureError={featureError}
        actionMessage={actionNotice?.message}
        actionTone={actionNotice?.tone}
        onToggleDht={() => toggleSessionFeature('dht')}
        onTogglePex={() => toggleSessionFeature('pex')}
      />

      {findOpen && <QuickFind onClose={() => setFindOpen(false)} onOpen={row => {
        setView('torrents')
        applySavedView({ filter: health?.native_engine ? row.hash : row.name })
        setSelected(new Set([row.hash]))
        setSelectedSnapshots(new Map([[row.hash, row]]))
        setSelectionAnchor(row.hash)
        setDetailHash(row.hash)
      }} actions={[
        {label: t('Add torrent'), run: () => setAddOpen(true)},
        ...(health?.native_engine ? [{label: t('Speed and queue'), run: () => setSpeedHashes([...selected])}] : []),
        {label: t('Settings'), run: () => setView('settings')},
        {label: t('Clear filters'), run: () => { applySavedView({}); setView('torrents') }},
        {label: t('Help'), run: () => setHelpOpen(true)},
      ]} />}
      {speedHashes && <SpeedDialog hashes={speedHashes} onClose={() => setSpeedHashes(null)} />}
      {addOpen && <AddTorrentDialog native={health?.native_engine} onClose={() => setAddOpen(false)} />}
      {helpOpen && <HelpDialog onClose={() => setHelpOpen(false)} />}
      {contextMenu && (
        <TorrentContextMenu
          menu={contextMenu}
          onClose={() => setContextMenu(null)}
          onProperties={() => setPropertiesHash(contextMenu.torrent.hash)}
          onEditSelected={() => setBulkEditOpen({ hashes: [...selected] })}
          onDetail={() => setDetailHash(contextMenu.torrent.hash)}
          onStart={() => runTorrent(contextMenu.torrent, 'start')}
          onStop={() => runTorrent(contextMenu.torrent, 'stop')}
          onRecheck={() => runTorrent(contextMenu.torrent, 'recheck')}
          onReannounce={() => runTorrent(contextMenu.torrent, 'reannounce')}
          onDelete={() => openDeleteDialog(contextMenu.torrent)}
          onCopyHash={() => navigator.clipboard?.writeText(contextMenu.torrent.hash)}
          onCopyName={() => navigator.clipboard?.writeText(contextMenu.torrent.name)}
          onToggleSequential={() => toggleSequential([contextMenu.torrent.hash])}
        />
      )}
      {propertiesTorrent && (
        <TorrentPropertiesDialog torrent={propertiesTorrent} onClose={() => setPropertiesHash(null)} />
      )}
      {bulkEditOpen && (
        <BulkEditDialog {...bulkEditOpen} onClose={() => setBulkEditOpen(null)} />
      )}
      {pendingDelete && (
        <DeleteDialog
          hiddenCount={pendingDelete.hashes.length - torrents.filter(torrent => deleting.has(torrent.hash)).length}
          pending={pendingDelete}
          busy={deleteBusy}
          onCancel={() => { if (!deleteBusy) setPendingDelete(null) }}
          onRemove={() => void deleteTorrents(pendingDelete, false)}
          onRemoveFiles={() => void deleteTorrents(pendingDelete, true)}
        />
      )}
    </div>
  )
}

function StandbyScreen({ onTakeOver }: { onTakeOver: () => void }) {
  return (
    <div style={{
      minHeight: '100vh', background: 'var(--bg)', color: 'var(--text)',
      display: 'grid', placeItems: 'center', padding: 24,
    }}>
      <div role="status" aria-live="polite" style={{
        width: 'min(460px, 100%)', border: '1px solid var(--border)', borderRadius: 8,
        background: 'var(--panel)', padding: 20, display: 'flex', flexDirection: 'column', gap: 12,
        boxShadow: '0 24px 60px var(--shadow)',
      }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <span aria-hidden="true" style={{
            width: 30, height: 30, borderRadius: 8, display: 'inline-grid', placeItems: 'center',
            color: 'var(--accent-text)', background: 'var(--accent-soft)', border: '1px solid var(--accent)',
            fontWeight: 900,
          }}>▣</span>
          <h1 style={{ margin: 0, fontWeight: 800, fontSize: 18 }}><LocalizedText source="TorrentNG is open in another tab" /></h1>
        </div>
        <div style={{ color: 'var(--muted)', fontSize: 13, lineHeight: 1.45 }}>
          <LocalizedText source="This tab is not connected to the API or WebSocket. Use one active tab for large libraries." /></div>
        <button type="button" onClick={onTakeOver} style={{
          width: 'fit-content', background: 'var(--accent-soft)', border: '1px solid var(--accent)',
          borderRadius: 5, color: 'var(--accent-text)', padding: '7px 11px', fontSize: 13, cursor: 'pointer',
        }}><LocalizedText source="Take over this tab" /></button>
      </div>
    </div>
  )
}

function SettingsView({ native, section, onSection, mediaInference, onMediaInference, themeId, themeMode, onTheme, onThemeMode, regionalFormat, onRegionalFormat, onSelectTracker }: {
  section: SettingsSection
  onSection: (section: SettingsSection) => void
  mediaInference: MediaInferenceMode
  onMediaInference: (mode: MediaInferenceMode) => void
  themeId: string
  themeMode: ThemeMode
  onTheme: (id: string) => void
  native: boolean
  onSelectTracker: (tracker: string) => void
  onThemeMode: (mode: ThemeMode) => void
  regionalFormat: string
  onRegionalFormat: (value: string) => void
}) {
  const { t, textProps } = useInterfaceLanguage()
  const localized = (source: string) => <span {...textProps(source)}>{t(source)}</span>
  const sections: Array<[SettingsSection, string, string]> = [
    ['library', 'Library', '▦'],
    ['engine', 'Backend', '⚙'],
    ['automation', 'Automation', '⟲'],
    ['security', 'Security', '🔒'],
    ['support', 'Support', '?'],
  ]
  function moveSection(current: SettingsSection, delta: number) {
    const index = sections.findIndex(([key]) => key === current)
    const next = sections[(index + delta + sections.length) % sections.length][0]
    preloadSettingsSection(next)
    onSection(next)
    window.setTimeout(() => document.getElementById(`settings-tab-${next}`)?.focus(), 0)
  }
  return (
    <>
      <aside className="tng-settings-sidebar" aria-label={t("Settings")} {...textProps('Settings')} style={{
        width: 220, flexShrink: 0, background: 'var(--panel)', borderRight: '1px solid var(--border)',
        padding: 12,
      }}>
        <div style={{ margin: '4px 4px 12px' }}>
          <h2 {...textProps('Settings')} style={{ margin: 0, fontSize: 16, fontWeight: 800, color: 'var(--text)' }}>{t("Settings")}</h2>
          <div {...textProps('Daemon, library, and browser controls')} style={{ fontSize: 11, color: 'var(--faint)', marginTop: 3 }}>{t('Daemon, library, and browser controls')}</div>
        </div>
        <div role="tablist" aria-label={t("Settings")} {...textProps('Settings')} aria-orientation="vertical">
        {sections.map(([key, label, icon]) => (
          <button
            key={key}
            type="button"
            id={`settings-tab-${key}`}
            role="tab"
            className="tng-settings-nav-button"
            data-active={section === key ? 'true' : 'false'}
            onPointerEnter={() => preloadSettingsSection(key)}
            onFocus={() => preloadSettingsSection(key)}
            onClick={() => {
              preloadSettingsSection(key)
              onSection(key)
            }}
            onKeyDown={event => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault()
                preloadSettingsSection(key)
                onSection(key)
              }
              if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
                event.preventDefault()
                moveSection(key, 1)
              }
              if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
                event.preventDefault()
                moveSection(key, -1)
              }
              if (event.key === 'Home') {
                event.preventDefault()
                moveSection(sections[0][0], 0)
              }
              if (event.key === 'End') {
                event.preventDefault()
                moveSection(sections[sections.length - 1][0], 0)
              }
            }}
            aria-selected={section === key}
            aria-controls={`settings-panel-${key}`}
            tabIndex={section === key ? 0 : -1}
            style={{
            width: '100%', display: 'grid', gridTemplateColumns: '22px 1fr auto', alignItems: 'center',
            textAlign: 'left', marginBottom: 4, gap: 7,
            background: section === key ? 'var(--accent-soft)' : 'transparent',
            border: '1px solid ' + (section === key ? 'var(--accent)' : 'transparent'),
            borderRadius: 5, color: section === key ? 'var(--accent-text)' : 'var(--muted)',
            padding: '7px 9px', fontSize: 13, cursor: 'pointer',
          }}>
            <span style={{ color: section === key ? 'var(--accent-text)' : 'var(--accent)', textAlign: 'center' }}>{icon}</span>
            <span {...textProps(label)}>{t(label)}</span>
            {section === key && <span style={{ color: 'var(--accent-text)', fontSize: 10 }}>●</span>}
          </button>
        ))}
        </div>
      </aside>
      <div style={{ flex: 1, overflowY: 'auto', background: 'var(--bg)' }}>
        <Suspense fallback={<SettingsPanelFallback />}>
        {section === 'library' && (<section id="settings-panel-library" role="tabpanel" aria-labelledby="settings-tab-library" tabIndex={0}>
          <PanelTitle title={localized('Library')} subtitle={localized('Categories, storage roots, and tracker summaries')} />
          <PanelFrame><CategoriesPanel /></PanelFrame>
          <PanelFrame><StoragePanel /></PanelFrame>
          <PanelFrame><MigrationPanel /></PanelFrame>
          <PanelFrame><TrackerHealthPanel onSelectTracker={onSelectTracker} /></PanelFrame>
        </section>)}
        {section === 'engine' && (<section id="settings-panel-engine" role="tabpanel" aria-labelledby="settings-tab-engine" tabIndex={0}>
          <PanelTitle title={localized('Backend')} subtitle={localized('Runtime diagnostics, settings, and capability checks')} />
          <PanelFrame><EnginePanel /></PanelFrame>
          <PanelFrame><UserAgentPanel /></PanelFrame>
          <PanelFrame><CrashSafetyPanel /></PanelFrame>
          <PanelFrame><LogsPanel /></PanelFrame>
        </section>)}
        {section === 'automation' && (<section id="settings-panel-automation" role="tabpanel" aria-labelledby="settings-tab-automation" tabIndex={0}>
          <PanelTitle title={localized('Automation')} subtitle={localized('Ratio groups, workflows, and RSS rules')} />
          <PanelFrame><RatioGroupsPanel /></PanelFrame>
          <PanelFrame><WorkflowsPanel native={native} /></PanelFrame>
          <PanelFrame><RssRulesPanel /></PanelFrame>
        </section>)}
        {section === 'security' && (<section id="settings-panel-security" role="tabpanel" aria-labelledby="settings-tab-security" tabIndex={0}>
          <PanelTitle title={localized('Security')} subtitle={localized('WebUI sign-in and API-token access')} />
          <PanelFrame><AuthPanel /></PanelFrame>
        </section>)}
        {section === 'support' && (<section id="settings-panel-support" role="tabpanel" aria-labelledby="settings-tab-support" tabIndex={0}>
          <PanelTitle title={localized('Support')} subtitle={localized('Appearance, community links, and project resources')} />
          <PanelFrame>
            <AppearancePanel
              mediaInference={mediaInference}
              onMediaInference={onMediaInference}
              themes={PALETTES}
              themeId={themeId}
              themeMode={themeMode}
              onTheme={onTheme}
              onThemeMode={onThemeMode}
              regionalFormat={regionalFormat}
              onRegionalFormat={onRegionalFormat}
            />
          </PanelFrame>
          <div style={{
            padding: 18, display: 'grid', gap: 10, maxWidth: 860,
            gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))',
          }}>
            <SupportCard icon="☊" title={translateInterface("Discord support")} href="https://discord.gg/5PyXBfvS6T" detail={translateInterface("Community support and release discussion")} />
            <SupportCard icon="⌘" title={translateInterface("GitHub project")} href="https://github.com/snapetech-org/TorrentNG" detail={translateInterface("Source, issues, and deployment files")} />
            <button type="button" onClick={() => window.dispatchEvent(new KeyboardEvent('keydown', { key: '?' }))} style={{
              ...supportButton, width: '100%', minHeight: 72, textAlign: 'left',
              display: 'grid', gridTemplateColumns: '32px 1fr', alignItems: 'center',
            }}>
              <span aria-hidden="true" style={{ fontSize: 18, textAlign: 'center' }}>?</span>
              <span>
                <span style={{ display: 'block', fontWeight: 700 }}><LocalizedText source="Open help" /></span>
                <span style={{ display: 'block', color: 'var(--faint)', fontSize: 12, marginTop: 2 }}><LocalizedText source="Shortcuts and workflow notes" /></span>
              </span>
            </button>
          </div>
        </section>)}
        </Suspense>
      </div>
    </>
  )
}

function SettingsPanelFallback() {
  return (
    <div role="status" aria-live="polite" style={{
      padding: 24,
      display: 'grid',
      gap: 10,
      color: 'var(--faint)',
      fontSize: 12,
    }}>
      <span className="tng-skeleton" style={{ width: 180, height: 12 }} />
      <span className="tng-skeleton" style={{ width: 'min(520px, 82%)', height: 10 }} />
      <span><LocalizedText source="Loading settings panel..." /></span>
    </div>
  )
}

function PanelTitle({ title, subtitle }: { title: React.ReactNode; subtitle: React.ReactNode }) {
  return (
    <div style={{
      padding: '18px 22px', borderBottom: '1px solid var(--border)',
      background: 'linear-gradient(180deg, color-mix(in srgb, var(--surface) 72%, transparent), transparent)',
    }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
        <div style={{
          width: 8, height: 24, borderRadius: 99,
          background: 'linear-gradient(180deg, var(--accent), var(--success))',
        }} />
        <div>
          <h2 style={{ margin: 0, fontSize: 17, fontWeight: 800, color: 'var(--text)' }}>{title}</h2>
          <div style={{ marginTop: 3, fontSize: 12, color: 'var(--faint)' }}>{subtitle}</div>
        </div>
      </div>
    </div>
  )
}

function PanelFrame({ children }: { children: React.ReactNode }) {
  return <div style={{ borderBottom: '1px solid var(--border)' }}>{children}</div>
}

function DeleteDialog({ pending, hiddenCount, busy, onCancel, onRemove, onRemoveFiles }: {
  hiddenCount: number
  pending: { hashes: string[]; torrents: TorrentSummary[] }
  busy: boolean
  onCancel: () => void
  onRemove: () => void
  onRemoveFiles: () => void
}) {
  const dialogRef = useDialogFocus(onCancel)
  const [allowHidden, setAllowHidden] = useState(false)
  const needsReview = hiddenCount > 0 && !allowHidden
  const preview = useRemovalImpact(pending.hashes)
  const impact = preview.data

  return (
    <div className="tng-modal-backdrop" role="presentation" onMouseDown={e => {
      if (!busy && e.target === e.currentTarget) onCancel()
    }} style={{
      position: 'fixed', inset: 0, background: 'rgba(2,6,23,0.72)', zIndex: 1150,
      display: 'grid', placeItems: 'center', padding: 24,
    }}>
      <div ref={dialogRef} className="tng-modal tng-delete-dialog" role="dialog" aria-modal="true" aria-labelledby="delete-torrent-title" aria-describedby="delete-torrent-description" tabIndex={-1} style={{
        width: 'min(480px, 100%)', background: 'var(--panel)', border: '1px solid var(--danger)',
        borderRadius: 8, boxShadow: '0 24px 60px var(--shadow)',
      }}>
        <div style={{ padding: 16, borderBottom: '1px solid var(--border)' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
            <span style={{
              display: 'inline-grid', placeItems: 'center', width: 26, height: 26,
              borderRadius: 999, background: 'color-mix(in srgb, var(--danger) 14%, transparent)',
              border: '1px solid color-mix(in srgb, var(--danger) 45%, var(--border))',
              color: 'var(--danger)', fontWeight: 800,
            }}>!</span>
            <h2 id="delete-torrent-title" style={{ margin: 0, fontSize: 16, fontWeight: 800, color: 'var(--danger)' }}><LocalizedText source="Delete torrent" /></h2>
          </div>
          <div style={{ marginTop: 8, color: 'var(--text)', fontSize: 13, lineHeight: 1.4, wordBreak: 'break-word' }}>
            {pending.hashes.length === 1 && pending.torrents[0]
              ? pending.torrents[0].name
              : <LocalizedText source={pending.hashes.length === 1 ? '{count} selected torrent' : '{count} selected torrents'} parameters={{ count: formatRegionalNumber(pending.hashes.length) }} />}
          </div>
          <div id="delete-torrent-description" style={{
            marginTop: 10, color: 'var(--faint)', fontSize: 12, lineHeight: 1.45,
            border: '1px solid var(--border)', borderRadius: 6, background: 'var(--surface)', padding: 9,
          }}>
            {hiddenCount > 0 && <label style={{display: 'block', color: 'var(--warning)', marginBottom: 8}}>
              <input type="checkbox" checked={allowHidden} onChange={event => setAllowHidden(event.target.checked)} />
              <LocalizedText source="Include {count} selected torrents outside the loaded list" parameters={{count: hiddenCount}} />
            </label>}
            <RemovalWarning failed={preview.isError} retry={() => void preview.refetch()} large={pending.hashes.length > 1024} />
            <SharedFiles impact={impact} />
            <LocalizedText source="Removing only the torrent keeps downloaded files. Deleting files removes the saved payload from disk." /></div>
        </div>
        <div style={{ padding: 14, display: 'flex', justifyContent: 'flex-end', gap: 8, flexWrap: 'wrap' }}>
          {busy && <div role="status" aria-live="polite" style={{ flex: '1 0 100%', color: 'var(--faint)', fontSize: 12 }}><LocalizedText source="Removing…" /></div>}
          <button type="button" className="tng-delete-cancel-action" onClick={onCancel} disabled={busy} data-dialog-initial-focus><LocalizedText source="Cancel" /></button>
          <RemovalActions key={JSON.stringify([pending.hashes, needsReview])} keep={onRemove} disabled={busy || needsReview}>
            <button type="button" className="tng-delete-action tng-delete-action-delete-files" onClick={onRemoveFiles} disabled={busy || needsReview || !preview.isSuccess || preview.isFetching || impact?.shared_files !== 0}><LocalizedText source="Delete torrent + files" /></button>
          </RemovalActions>
        </div>
      </div>
    </div>
  )
}

const supportLink: React.CSSProperties = {
  color: 'var(--accent)',
  textDecoration: 'none',
  fontSize: 14,
}

function SupportCard({ icon, title, href, detail }: { icon: string; title: string; href: string; detail: string }) {
  return (
    <a className="tng-card-link" style={{
      ...supportLink,
      display: 'grid',
      gridTemplateColumns: '32px 1fr',
      alignItems: 'center',
      gap: 10,
      minHeight: 70,
      border: '1px solid var(--border)',
      borderRadius: 7,
      background: 'var(--surface)',
      padding: 12,
    }} href={href} target="_blank" rel="noreferrer">
      <span aria-hidden="true" style={{ color: 'var(--accent)', fontSize: 18, textAlign: 'center' }}>{icon}</span>
      <span>
        <span style={{ display: 'block', color: 'var(--text)', fontWeight: 700 }}>{title}</span>
        <span style={{ display: 'block', color: 'var(--faint)', fontSize: 12, marginTop: 2 }}>{detail}</span>
        <span style={{ display: 'block', color: 'var(--accent)', fontSize: 11, marginTop: 4, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{href.replace(/^https?:\/\//, '')}</span>
      </span>
    </a>
  )
}

const supportButton: React.CSSProperties = {
  width: 'fit-content',
  background: 'var(--accent-soft)',
  border: '1px solid var(--accent)',
  borderRadius: 5,
  color: 'var(--accent-text)',
  padding: '6px 10px',
  fontSize: 13,
  cursor: 'pointer',
}

function LoginScreen({ message, onLogin }: {
  message: string
  onLogin: (username: string, password: string) => Promise<void>
}) {
  const oidcFailureSource = 'Single sign-on failed. Check account access and try again.'
  const installHint = typeof window === 'undefined'
    ? null
    : new URLSearchParams(window.location.search).get('tng-install')
  const isUnraidInstall = installHint === 'unraid-native' || installHint === 'unraid-webui'
  const helpLinkStyle: React.CSSProperties = {
    color: 'var(--accent)', textUnderlineOffset: 3,
  }
  const [username, setUsername] = useState('torrentng')
  const [password, setPassword] = useState('')
  const [oidcAvailable, setOidcAvailable] = useState(false)
  const [oidcProvider, setOidcProvider] = useState('generic')
  const [error, setError] = useState(() =>
    message || (new URLSearchParams(window.location.search).has('oidc-error')
      ? oidcFailureSource
      : ''),
  )
  const [busy, setBusy] = useState(false)
  const oidcPresentation = getOidcProviderPresentation(oidcProvider)

  useEffect(() => {
    setError(message || (new URLSearchParams(window.location.search).has('oidc-error')
      ? oidcFailureSource
      : ''))
  }, [message])

  useEffect(() => {
    let active = true
    void api.auth.oidcEnabled().then(status => {
      if (active) {
        setOidcAvailable(status.enabled)
        setOidcProvider(status.provider)
      }
    })
    return () => { active = false }
  }, [])

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError('')
    try {
      await onLogin(username.trim(), password)
    } catch (err) {
      setError(err instanceof AuthError ? err.message : translateInterface('Login failed.'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div style={{
      minHeight: '100vh', background: 'var(--bg)', color: 'var(--text)',
      display: 'grid', placeItems: 'center', padding: 24,
    }}>
      <form className="tng-card tng-login-card" onSubmit={submit} style={{
        width: 'min(360px, 100%)', border: '1px solid var(--border)', borderRadius: 8,
        background: 'var(--panel)', padding: 20, display: 'flex', flexDirection: 'column', gap: 12,
        boxShadow: '0 24px 60px var(--shadow)',
      }}>
        <div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <span aria-hidden="true" style={{
              width: 10, height: 10, borderRadius: 3,
              background: 'linear-gradient(135deg, var(--accent), var(--success))',
            }} />
            <h1 style={{ margin: 0, fontWeight: 800, fontSize: 18 }}>TorrentNG</h1>
          </div>
          <details className="tng-login-help">
            <summary><LocalizedText source="Login help:" /></summary>
            <div className="tng-login-help-content">
              <p><LocalizedRichText
                source="Fresh installs generate a unique WebUI password. Run {nativeCommand} on the native daemon, or run {webuiCommand} in the WebUI service console to retrieve it. You can use an API token in either login field."
                parameters={{ nativeCommand: <code>torrentngd auth-token</code>, webuiCommand: <code>torrentng auth-token</code> }}
              /></p>
              {isUnraidInstall && <p><LocalizedRichText
                source="On Unraid, find the API token in the native container template's {nativeSetting} field or the WebUI service template's {webuiSetting} field. Native config accepts {tokenConfig} or {tokenFileConfig}; the WebUI service accepts {tngApiTokens} or {rtngApiTokens}."
                parameters={{
                  nativeSetting: <strong><LocalizedText source="API Token" /></strong>,
                  webuiSetting: <strong><LocalizedText source="API Tokens" /></strong>,
                  tokenConfig: <code>[auth].api_tokens</code>,
                  tokenFileConfig: <code>[auth].api_tokens_file</code>,
                  tngApiTokens: <code>TNG_API_TOKENS</code>,
                  rtngApiTokens: <code>RTNG_API_TOKENS</code>,
                }}
              /></p>}
              <nav aria-label={translateInterface("Sign-in instructions")} {...interfaceTextProps("Sign-in instructions")}>
                <a
                  href="https://github.com/snapetech-org/TorrentNG/blob/main/README.md#try-the-torrentng-engine"
                  target="_blank"
                  rel="noopener noreferrer"
                  style={helpLinkStyle}
                >
                  Docker Engine</a>
                {' · '}
                <a
                  href="https://github.com/snapetech-org/TorrentNG/blob/main/docs/NATIVE_DEPLOYMENT.md#webui-login"
                  target="_blank"
                  rel="noopener noreferrer"
                  style={helpLinkStyle}
                >
                  <LocalizedText source="Linux / Kubernetes" /></a>
                {' · '}
                <a
                  href="https://github.com/snapetech-org/TorrentNG/blob/main/sidecar/README.md#webui-login"
                  target="_blank"
                  rel="noopener noreferrer"
                  style={helpLinkStyle}
                >
                  <LocalizedText source="Docker + existing client" /></a>
                {isUnraidInstall && <>{' · '}<a
                  href="https://github.com/snapetech-org/TorrentNG/blob/main/deploy/unraid/README.md#webui-login"
                  target="_blank"
                  rel="noopener noreferrer"
                  style={helpLinkStyle}
                >
                  Unraid
                </a></>}
                {' · '}
                <a
                  href="https://github.com/snapetech-org/TorrentNG/blob/main/packaging/yunohost/doc/POST_INSTALL.md#first-sign-in"
                  target="_blank"
                  rel="noopener noreferrer"
                  style={helpLinkStyle}
                >
                  YunoHost
                </a>
              </nav>
            </div>
          </details>
        </div>
        <label className="tng-form-card" style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12, color: 'var(--muted)' }}>
          <LocalizedText source="Username or API token" /><input
            id="tng-login-username"
            name="username"
            autoFocus
            value={username}
            onChange={e => setUsername(e.target.value)}
            autoComplete="username"
            style={{
              background: 'var(--surface)', border: '1px solid var(--border-strong)', borderRadius: 5,
              color: 'var(--text)', padding: '8px 10px', fontSize: 14,
            }}
          />
        </label>
        <label className="tng-form-card" style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12, color: 'var(--muted)' }}>
          <LocalizedText source="Password or API token" /><input
            id="tng-login-password"
            name="password"
            type="password"
            value={password}
            onChange={e => setPassword(e.target.value)}
            autoComplete="current-password"
            style={{
              background: 'var(--surface)', border: '1px solid var(--border-strong)', borderRadius: 5,
              color: 'var(--text)', padding: '8px 10px', fontSize: 14,
            }}
          />
        </label>
        {error && <div role="alert" aria-live="assertive" style={{
          color: 'var(--danger)', fontSize: 12,
          background: 'color-mix(in srgb, var(--danger) 9%, var(--surface))',
          border: '1px solid color-mix(in srgb, var(--danger) 45%, var(--border))',
          borderRadius: 6, padding: '8px 9px',
        }}>{error === oidcFailureSource ? <LocalizedText source={oidcFailureSource} /> : <LocalizedErrorText message={error} />}</div>}
        <button type="submit" disabled={busy} style={{
          marginTop: 4, background: busy ? 'var(--surface-2)' : 'var(--accent-soft)',
          border: '1px solid var(--accent)', borderRadius: 5, color: 'var(--accent-text)',
          padding: '8px 12px', fontSize: 13, cursor: busy ? 'default' : 'pointer',
        }}>
          {busy ? <LocalizedText source="Signing in..." /> : <LocalizedText source="Sign in" />}
        </button>
        {oidcAvailable && <a href={api.auth.oidcLoginUrl()} style={{
          display: 'block', textAlign: 'center', color: 'var(--accent)',
          border: '1px solid var(--border-strong)', borderRadius: 5,
          padding: '8px 12px', fontSize: 13, textDecoration: 'none',
        }}><svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" style={{ marginRight: 8, verticalAlign: 'middle' }}>
          <use href={`${api.auth.oidcProviderIconsUrl()}#oidc-${oidcPresentation.icon}`} />
        </svg><LocalizedText source="Continue with {provider}" parameters={{ provider: oidcPresentation.label }} /></a>}
        {oidcAvailable && <a href={oidcPresentation.setupUrl} target="_blank" rel="noopener noreferrer"
          aria-label={`${oidcPresentation.label} identity provider setup guide (opens in a new tab)`} style={{
          display: 'block', marginTop: 8, textAlign: 'center', color: 'var(--muted)', fontSize: 12,
        }}><LocalizedText source="Provider setup guide" /> <span aria-hidden="true">↗</span></a>}
      </form>
    </div>
  )
}

const themeSelectStyle: React.CSSProperties = {
  flex: '0 0 auto',
  width: 132,
  background: 'var(--surface)',
  border: '1px solid var(--border-strong)',
  borderRadius: 5,
  color: 'var(--text)',
  padding: '3px 7px',
  fontSize: 12,
  outline: 'none',
}

const themeButtonStyle: React.CSSProperties = {
  flex: '0 0 auto',
  background: 'var(--surface)',
  border: '1px solid var(--border-strong)',
  borderRadius: 5,
  color: 'var(--muted)',
  padding: '3px 10px',
  fontSize: 12,
  cursor: 'pointer',
  whiteSpace: 'nowrap',
}
