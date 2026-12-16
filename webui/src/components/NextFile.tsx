import { useState } from 'react'
import { api, type TorrentFile } from '../api/client'
import { LocalizedText } from '../lib/LocalizedText'
import { rankFiles, stillEligible } from '../lib/nextFile'

export function NextFile({
  hash,
  rate,
  files,
  busy,
  apply,
}: {
  hash: string
  rate: number
  files: TorrentFile[]
  busy: boolean
  apply: (fn: () => Promise<void>) => Promise<void>
}) {
  const [minutes, setMinutes] = useState(45)
  const [open, setOpen] = useState(false)
  const [selected, select] = useState<number>()
  const ranked = open ? rankFiles(files, rate, minutes) : []
  const candidate =
    selected === undefined
      ? ranked[0]
      : ranked.find((r) => r.f.index === selected)
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <LocalizedText source="Finish one file first" />
      </summary>
      {open && (
        <>
          <label>
            <LocalizedText source="Minutes available" />{' '}
            <input
              type="number"
              min={1}
              max={1440}
              value={minutes}
              onChange={(e) => setMinutes(e.target.valueAsNumber || 0)}
            />
          </label>
          {!ranked.length ? (
            <p>
              <LocalizedText source="No unfinished media with known progress at normal priority." />
            </p>
          ) : (
            <>
              <label>
                <LocalizedText source="Next file" />{' '}
                <select
                  style={{ maxWidth: '100%' }}
                  value={candidate?.f.index ?? ''}
                  onChange={(e) => select(Number(e.target.value))}
                >
                  {!candidate && (
                    <option value="" disabled>
                      <LocalizedText source="Choose another file" />
                    </option>
                  )}
                  {ranked.map(({ f }) => (
                    <option key={f.index} value={f.index}>
                      {f.path}
                    </option>
                  ))}
                </select>
              </label>
              {candidate && (
                <p>
                  {candidate.seconds == null ? (
                    <LocalizedText source="No current rate" />
                  ) : (
                    <LocalizedText
                      source="Best case at current rate · {minutes} min"
                      parameters={{
                        minutes: Math.ceil(candidate.seconds / 60),
                      }}
                    />
                  )}
                  {candidate.fits === false && (
                    <LocalizedText spaceBefore source="Over budget" />
                  )}
                </p>
              )}
              <p>
                <LocalizedText source="Raises one file to High. Other files may slow down. Shared pieces can add extra data. Existing priorities stay unchanged." />
              </p>
              <button
                type="button"
                disabled={
                  !candidate ||
                  busy ||
                  !Number.isInteger(minutes) ||
                  minutes < 1 ||
                  minutes > 1440
                }
                onClick={() => {
                  if (!candidate) return
                  void apply(async () => {
                    if (
                      !stillEligible(
                        candidate.f,
                        await api.torrents.files(hash),
                      )
                    )
                      throw new Error('File selection changed. Review again.')
                    await api.torrents.setFilePriority(
                      hash,
                      [candidate.f.index],
                      2,
                    )
                  })
                }}
              >
                <LocalizedText source="Raise priority" />
              </button>
            </>
          )}
        </>
      )}
    </details>
  )
}
