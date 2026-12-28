import { useMemo, useRef, useState, useEffect, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Can } from '@/components/auth'
import { PERMISSIONS } from '@/lib/permissions.generated'
import {
    StorageLocationWithWarehouse,
    StorageLocationType,
    StorageLayoutItem,
} from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import {
    Loader2,
    Lock,
    Unlock,
    Save,
    Plus,
    Package,
    DoorOpen,
    Square,
} from 'lucide-react'
import { GridLayout, noCompactor, useContainerWidth, type Layout } from 'react-grid-layout'
import 'react-grid-layout/css/styles.css'
import 'react-resizable/css/styles.css'

const COLS = 12
const MARGIN = 12
const DEFAULT_ROW_HEIGHT = 60
const MIN_ROW_HEIGHT = 30

// 預設顏色
const DEFAULT_COLORS: Record<StorageLocationType, string> = {
    shelf: '#3b82f6',  // blue
    rack: '#10b981',   // green
    zone: '#f59e0b',   // amber
    bin: '#6366f1',    // indigo
    wall: '#475569',   // slate-600
    door: '#94a3b8',   // slate-400
    window: '#bae6fd', // sky-200
}

interface GridLayoutItem {
    i: string
    x: number
    y: number
    w: number
    h: number
    minW?: number
    minH?: number
}

interface StorageGridProps {
    layout: GridLayoutItem[]
    rowHeight: number
    isEditMode: boolean
    onLayoutChange: (layout: Layout) => void
    children: ReactNode
}

/**
 * 儲位網格：自行量測容器寬度後才渲染。
 * 獨立成元件是因為 useContainerWidth 只在掛載時綁定容器，
 * 而外層在載入中／無儲位時不會渲染網格。
 */
function StorageGrid({ layout, rowHeight, isEditMode, onLayoutChange, children }: StorageGridProps) {
    const { width, mounted, containerRef } = useContainerWidth({ measureBeforeMount: true })

    return (
        <div ref={containerRef}>
            {mounted && (
                <GridLayout
                    className="layout"
                    width={width}
                    layout={layout}
                    gridConfig={{
                        cols: COLS,
                        rowHeight,
                        margin: [MARGIN, MARGIN],
                        containerPadding: [0, 0],
                    }}
                    // threshold 0：按下即可拖曳，沿用升級前的手感（v3 預設要先移動 3px）
                    dragConfig={{ enabled: isEditMode, threshold: 0 }}
                    resizeConfig={{ enabled: isEditMode }}
                    compactor={noCompactor}
                    onLayoutChange={onLayoutChange}
                >
                    {children}
                </GridLayout>
            )}
        </div>
    )
}

interface StorageLocationEditorProps {
    locations: StorageLocationWithWarehouse[]
    isLoading: boolean
    isEditMode: boolean
    setIsEditMode: (v: boolean | ((v: boolean) => boolean)) => void
    onLayoutChange: (layout: StorageLayoutItem[]) => void
    onSaveLayout: () => void
    isSavingLayout: boolean
    hasUnsavedChanges: boolean
    onAddLocationClick: () => void
    selectedLocationId: string | null
    onLocationClick: (loc: StorageLocationWithWarehouse) => void
}

export function StorageLocationEditor({
    locations,
    isLoading,
    isEditMode,
    setIsEditMode,
    onLayoutChange,
    onSaveLayout,
    isSavingLayout,
    hasUnsavedChanges,
    onAddLocationClick,
    selectedLocationId,
    onLocationClick,
}: StorageLocationEditorProps) {
    const { t } = useTranslation()
    const containerRef = useRef<HTMLDivElement>(null)
    const [rowHeight, setRowHeight] = useState(DEFAULT_ROW_HEIGHT)

    useEffect(() => {
        const el = containerRef.current
        if (!el) return
        const observer = new ResizeObserver((entries) => {
            const width = entries[0].contentRect.width
            const colWidth = (width - MARGIN * (COLS - 1)) / COLS
            setRowHeight(Math.max(Math.round(colWidth), MIN_ROW_HEIGHT))
        })
        observer.observe(el)
        return () => observer.disconnect()
    }, [])

    // 轉換為 react-grid-layout 格式
    const gridLayout: GridLayoutItem[] = useMemo(() => {
        return locations.map((loc) => ({
            i: loc.id,
            x: loc.col_index,
            y: loc.row_index,
            w: loc.width || 2,
            h: loc.height || 2,
            minW: 1,
            minH: 1,
        }))
    }, [locations])

    const handleInternalLayoutChange = (newLayout: Array<{ i: string; x: number; y: number; w: number; h: number }>) => {
        if (!isEditMode) return
        const items: StorageLayoutItem[] = newLayout.map((item) => ({
            id: item.i,
            row_index: item.y,
            col_index: item.x,
            width: item.w,
            height: item.h,
        }))
        onLayoutChange(items)
    }

    if (isLoading) {
        return (
            <div className="flex items-center justify-center py-16 border rounded-lg bg-muted min-h-[480px]">
                <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
            </div>
        )
    }

    return (
        <div className="rounded-xl border bg-card shadow-xs p-5 space-y-4">
            <div className="flex items-center justify-between">
                <div className="flex items-center gap-2">
                    <h3 className="text-lg font-semibold">{t('erpDocs.warehouse.layoutDiagram')}</h3>
                    {isEditMode && (
                        <Badge variant="outline" className="text-status-info-text border-status-info-border bg-status-info-bg">
                            {t('erpDocs.warehouse.editor.editMode')}
                        </Badge>
                    )}
                </div>
                <div className="flex items-center gap-2">
                    <Can permission={PERMISSIONS.ERP_STORAGE_CREATE}>
                      <Button
                          size="sm"
                          onClick={onAddLocationClick}
                          className="bg-primary hover:bg-primary/90 text-white"
                      >
                          <Plus className="h-4 w-4 mr-1" />
                          {t('erpDocs.warehouse.editor.addLocation')}
                      </Button>
                    </Can>
                    <Can permission={PERMISSIONS.ERP_STORAGE_EDIT}>
                      <Button
                          variant="outline"
                          size="sm"
                          onClick={() => setIsEditMode((v) => !v)}
                      >
                          {isEditMode ? (
                              <>
                                  <Lock className="h-4 w-4 mr-1" />
                                  {t('erpDocs.warehouse.editor.lockLayout')}
                              </>
                          ) : (
                              <>
                                  <Unlock className="h-4 w-4 mr-1" />
                                  {t('erpDocs.warehouse.editor.unlockLayout')}
                              </>
                          )}
                      </Button>
                      {isEditMode && hasUnsavedChanges && (
                          <Button
                              size="sm"
                              onClick={onSaveLayout}
                              disabled={isSavingLayout}
                          >
                              {isSavingLayout && (
                                  <Loader2 className="h-4 w-4 mr-1 animate-spin" />
                              )}
                              <Save className="h-4 w-4 mr-1" />
                              {t('erpDocs.warehouse.editor.saveLayout')}
                          </Button>
                      )}
                    </Can>
                </div>
            </div>

            {isEditMode && (
                <div className="p-3 bg-status-info-bg border border-status-info-border rounded-lg text-xs text-status-info-text">
                    {t('erpDocs.warehouse.editor.editHint')}
                </div>
            )}

            <div ref={containerRef} className="border rounded-lg bg-muted/30 p-4 min-h-[480px] relative">
                {locations.length > 0 ? (
                    <StorageGrid
                        layout={gridLayout}
                        rowHeight={rowHeight}
                        isEditMode={isEditMode}
                        onLayoutChange={(layout) => handleInternalLayoutChange([...layout])}
                    >
                        {locations.map((loc) => {
                            const isSelected = selectedLocationId === loc.id
                            const isStructural = ['wall', 'door', 'window'].includes(loc.location_type)
                            
                            // 根據類型決定圖示
                            const getIcon = () => {
                                if (loc.location_type === 'door') return <DoorOpen className="h-5 w-5 opacity-40" />
                                if (loc.location_type === 'wall') return <Square className="h-5 w-5 opacity-20" />
                                if (loc.location_type === 'window') return <Square className="h-5 w-5 opacity-40 text-primary" />
                                return null
                            }

                            // 建築結構特殊樣式
                            const structuralStyles: React.CSSProperties = {}
                            if (loc.location_type === 'window') {
                                structuralStyles.backgroundImage = 'repeating-linear-gradient(45deg, transparent, transparent 5px, rgba(255,255,255,0.2) 5px, rgba(255,255,255,0.2) 10px)'
                            } else if (loc.location_type === 'door') {
                                structuralStyles.borderRadius = '4px 4px 40px 4px'
                            }

                            return (
                                <div
                                    key={loc.id}
                                    className={`rounded shadow-xs overflow-hidden transition-all ${
                                        isEditMode
                                            ? 'cursor-move ring-1 ring-blue-200'
                                            : isStructural
                                              ? 'pointer-events-none opacity-80' // 結構在鎖定模式下不可點擊
                                              : 'cursor-pointer hover:shadow-md'
                                    } ${
                                        isSelected && !isEditMode
                                            ? 'ring-2 ring-offset-2 ring-blue-500 z-10 scale-[1.02]'
                                            : ''
                                    }`}
                                    style={{
                                        backgroundColor: loc.color || DEFAULT_COLORS[loc.location_type],
                                        border: isSelected && !isEditMode ? '2px solid white' : 'none',
                                        ...structuralStyles,
                                    }}
                                    onClick={() => {
                                        if (isEditMode || isStructural) return
                                        onLocationClick(loc)
                                    }}
                                >
                                    <div className="h-full p-2 flex flex-col justify-between text-white overflow-hidden relative">
                                        {/* 背景裝飾圖示 */}
                                        <div className="absolute right-1 bottom-1">
                                            {getIcon()}
                                        </div>

                                        <div className="relative z-10">
                                            {!isStructural && (
                                                <>
                                                    <div className="font-bold text-sm truncate leading-tight">
                                                        {loc.name || loc.code}
                                                    </div>
                                                    <div className="text-[10px] opacity-80 truncate uppercase tracking-tighter">
                                                        {loc.code}
                                                    </div>
                                                </>
                                            )}
                                            {isStructural && (
                                                <>
                                                    {loc.name && (
                                                        <div className="font-bold text-sm truncate leading-tight">
                                                            {loc.name}
                                                        </div>
                                                    )}
                                                    <div className="text-[10px] font-medium opacity-60">
                                                        {t(`erpDocs.warehouse.locationType.${loc.location_type}`)}
                                                    </div>
                                                </>
                                            )}
                                        </div>

                                        {!isStructural && (
                                            <div className="flex items-center justify-between mt-auto relative z-10">
                                                <div className="flex items-center gap-0.5 text-[10px] bg-black/10 px-1 rounded">
                                                    <Package className="h-2.5 w-2.5" />
                                                    <span>
                                                        {loc.current_count}
                                                        {loc.capacity && `/${loc.capacity}`}
                                                    </span>
                                                </div>
                                            </div>
                                        )}
                                    </div>
                                </div>
                            )
                        })}
                    </StorageGrid>
                ) : (
                    <div className="flex flex-col items-center justify-center h-full text-muted-foreground bg-white/50 rounded-lg">
                        <Package className="h-12 w-12 mb-2 opacity-20" />
                        <p className="text-sm">{t('erpDocs.warehouse.editor.empty')}</p>
                    </div>
                )}
            </div>
        </div>
    )
}
