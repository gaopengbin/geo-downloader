import { useEffect, useState } from 'react'
import { useSelectionStore, type ImportedFeature } from '@/store/selection-store'

export type DownloadDispatchMode = 'merge' | 'split'

export function useMultiFeatureSubmit() {
  const features = useSelectionStore((s) => s.features)
  const [mode, setMode] = useState<DownloadDispatchMode>('merge')
  useEffect(() => {
    if (!features || features.length <= 1) setMode('merge')
  }, [features])

  // A split is a list of independent request inputs. Submitting one feature
  // must not move the map or overwrite the user's persisted selection.
  const showModeSelector = !!features && features.length > 1
  const splitFeatures = showModeSelector && mode === 'split' ? features : null
  const runSubmit = async (submit: (feature?: ImportedFeature) => Promise<unknown>) => {
    if (splitFeatures) {
      for (const feature of splitFeatures) await submit(feature)
    } else {
      await submit()
    }
  }
  return { features, showModeSelector, mode, setMode, splitFeatures, runSubmit }
}
