import { useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { InventoryOnHand } from '@/lib/api'
import { TableCell, TableRow } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { TableErrorRow } from '@/components/ui/empty-state'
import { Can } from '@/components/auth'
import { PERMISSIONS } from '@/lib/permissions.generated'
import { Loader2, ChevronRight, AlertTriangle, PackagePlus, History } from 'lucide-react'
import { formatNumber, formatCurrency, formatDate, formatUom, cn } from '@/lib/utils'
import { isMissingCost } from '@/pages/reports/inventoryValue'
import type { UnassignedInventoryItem } from '@/types/erp'
import { AssignToShelfDialog } from './AssignToShelfDialog'

/** 效期日期 Badge：依剩餘天數顯示不同顏色 */
function ExpiryDateBadge({ date }: { date: string }) {
  const { t } = useTranslation()
  const today = new Date()
  today.setHours(0, 0, 0, 0)
  const expiry = new Date(date)
  const diffDays = Math.ceil((expiry.getTime() - today.getTime()) / 86_400_000)

  if (diffDays < 0) {
    return (
      <span className="inline-flex items-center px-2 py-0.5 rounded-full bg-destructive/15 text-destructive text-xs font-medium">
        {t('erpDocs.inventory.row.expired', { date })}
      </span>
    )
  }
  if (diffDays <= 30) {
    return (
      <span className="inline-flex items-center px-2 py-0.5 rounded-full bg-status-warning-solid/15 text-status-warning-text text-xs font-medium">
        {t('erpDocs.inventory.row.expiresIn', { days: diffDays, date })}
      </span>
    )
  }
  return <span className="text-sm">{date}</span>
}

/** 全倉庫概覽模式下，展開行顯示批號明細 */
function BatchDetailRows({
  warehouseId,
  productId,
  batchFilter,
  colSpan,
}: {
  warehouseId: string
  productId: string
  batchFilter?: string
  colSpan: number
}) {
  const { t } = useTranslation()
  const params: Record<string, string> = { warehouse_id: warehouseId, product_id: productId }
  if (batchFilter) params.batch_no = batchFilter

  const { data, isLoading, isLoadingError, refetch } = useQuery({
    queryKey: ['inventory', 'batch-detail', warehouseId, productId, batchFilter],
    queryFn: async () => {
      const res = await api.get<InventoryOnHand[]>('/inventory/on-hand', { params })
      return res.data
    },
  })

  const { data: unassigned, isLoadingError: unassignedFailed, refetch: refetchUnassigned } = useQuery({
    queryKey: ['inventory', 'unassigned', warehouseId, productId],
    queryFn: async () => {
      const res = await api.get<UnassignedInventoryItem[]>('/inventory/unassigned', {
        params: { warehouse_id: warehouseId, product_id: productId },
      })
      return res.data
    },
  })

  const unassignedQty = unassigned?.[0] ? parseFloat(unassigned[0].qty_unassigned) : 0
  const unassignedInfo = unassigned?.[0]
  const [assignDialogOpen, setAssignDialogOpen] = useState(false)

  if (isLoading) {
    return (
      <TableRow className="bg-muted/20">
        <TableCell colSpan={colSpan} className="py-3 pl-12">
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            {t('erpDocs.inventory.row.loadingBatchDetail')}
          </div>
        </TableCell>
      </TableRow>
    )
  }

  if (isLoadingError) return <TableErrorRow colSpan={colSpan} onRetry={refetch} />

  if (!data || data.length === 0) {
    return (
      <TableRow className="bg-muted/20">
        <TableCell colSpan={colSpan} className="py-3 pl-12 text-sm text-muted-foreground">
          {t('erpDocs.inventory.row.noBatchDetail')}
        </TableCell>
      </TableRow>
    )
  }

  return (
    <>
      {data.map((d, i) => (
        <TableRow key={`${d.storage_location_id ?? 'none'}-${d.batch_no ?? i}`} className="bg-muted/20 text-sm">
          <TableCell className="pl-12 text-muted-foreground">
            {d.storage_location_name ?? d.storage_location_code ?? '—'}
          </TableCell>
          <TableCell>
            <div className="flex items-center gap-2">
              {d.batch_no ? (
                <Link
                  to={`/inventory/lot-movements?product_id=${productId}&batch_no=${encodeURIComponent(d.batch_no)}${d.expiry_date ? `&expiry_date=${d.expiry_date}` : ''}&sku=${encodeURIComponent(d.product_sku)}`}
                  className="inline-flex items-center px-2 py-0.5 rounded-full bg-primary/10 text-primary text-xs font-mono font-medium hover:underline"
                  title={t('erpDocs.inventory.viewLotHistory')}
                >
                  {d.batch_no}
                </Link>
              ) : (
                <span className="inline-flex items-center px-2 py-0.5 rounded-full bg-primary/10 text-primary text-xs font-mono font-medium">
                  {t('erpDocs.shared.noBatch')}
                </span>
              )}
              {d.expiry_date && (
                <span className="text-xs text-muted-foreground">
                  {t('erpDocs.shared.expiryLabel', { date: d.expiry_date })}
                </span>
              )}
            </div>
          </TableCell>
          <TableCell className="text-right font-medium">
            {formatNumber(d.qty_on_hand, 0)}
          </TableCell>
          <TableCell>
            <span className="text-xs px-1.5 py-0.5 border rounded-md bg-background">
              {formatUom(d.base_uom)}
            </span>
          </TableCell>
          <TableCell className="text-right text-muted-foreground hidden md:table-cell">—</TableCell>
          <TableCell className="text-right text-muted-foreground hidden md:table-cell">—</TableCell>
          <TableCell className="text-right text-muted-foreground hidden md:table-cell">—</TableCell>
          <TableCell className="text-sm text-muted-foreground/60 italic hidden lg:table-cell">
            {d.last_updated_at ? formatDate(d.last_updated_at) : '-'}
          </TableCell>
        </TableRow>
      ))}
      {unassignedFailed && (
        <TableErrorRow
          colSpan={colSpan}
          message={t('erpDocs.inventory.row.unassignedLoadFailed')}
          onRetry={refetchUnassigned}
        />
      )}
      {unassignedQty > 0 && unassignedInfo && (
        <>
          <TableRow className="bg-status-warning-bg/50 text-sm">
            <TableCell className="pl-12" colSpan={2}>
              <div className="flex items-center gap-1.5 text-status-warning-text italic">
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                {t('erpDocs.inventory.row.unassignedStock')}
              </div>
            </TableCell>
            <TableCell className="text-right font-medium text-status-warning-text">
              {formatNumber(unassignedQty, 0)}
            </TableCell>
            <TableCell colSpan={Math.max(colSpan - 3, 1)}>
              <Can permission={PERMISSIONS.ERP_STOCK_ADJUST}>
                <Button
                  size="sm"
                  variant="outline"
                  className="h-7 gap-1.5"
                  onClick={() => setAssignDialogOpen(true)}
                >
                  <PackagePlus className="h-3.5 w-3.5" />
                  {t('erpDocs.inventory.row.assignToLocation')}
                </Button>
              </Can>
            </TableCell>
          </TableRow>
          <AssignToShelfDialog
            open={assignDialogOpen}
            onOpenChange={setAssignDialogOpen}
            warehouseId={unassignedInfo.warehouse_id}
            warehouseName={unassignedInfo.warehouse_name}
            productId={unassignedInfo.product_id}
            productName={unassignedInfo.product_name}
            productSku={unassignedInfo.product_sku}
            unassignedQty={unassignedQty}
            baseUom={unassignedInfo.base_uom}
          />
        </>
      )}
    </>
  )
}

/** 單一庫存列（含可展開批號明細） */
export function InventoryRow({
  item,
  isLowStock,
  isShelfQuery,
  showBatchColumns,
  isOverviewMode,
  isExpanded,
  onToggleExpand,
  colCount,
  batchFilter,
}: {
  item: InventoryOnHand
  /** 該品項的全公司合計是否偏低（後端判斷），不看本列數量 */
  isLowStock: boolean
  isShelfQuery: boolean
  showBatchColumns: boolean
  isOverviewMode: boolean
  isExpanded: boolean
  onToggleExpand: () => void
  colCount: number
  batchFilter?: string
}) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  return (
    <>
      <TableRow
        className={cn(
          'group transition-colors',
          isOverviewMode ? 'cursor-pointer hover:bg-muted/50' : 'hover:bg-muted/50',
          isExpanded && 'bg-muted/30',
        )}
        onClick={isOverviewMode ? onToggleExpand : undefined}
      >
        <TableCell className="font-medium">
          <div className="flex items-center gap-1.5">
            {isOverviewMode && (
              <ChevronRight
                className={cn(
                  'h-4 w-4 text-muted-foreground/50 transition-transform shrink-0',
                  isExpanded && 'rotate-90',
                )}
              />
            )}
            {item.warehouse_name}
          </div>
        </TableCell>
        {isShelfQuery && (
          <TableCell>
            <span className="inline-flex items-center px-2 py-0.5 rounded-full bg-secondary text-secondary-foreground text-xs font-medium">
              {item.storage_location_name ?? item.storage_location_code ?? '-'}
            </span>
          </TableCell>
        )}
        <TableCell>
          <div className="flex items-center justify-between gap-2">
            <div className="flex flex-col">
              <span className="font-semibold text-foreground">{item.product_name}</span>
              <span className="text-xs text-muted-foreground/70 font-mono italic">{item.product_sku}</span>
            </div>
            <Button
              size="icon"
              variant="ghost"
              className="h-7 w-7 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
              title={t('erpDocs.inventory.row.viewLedger')}
              aria-label={t('erpDocs.inventory.row.viewLedger')}
              onClick={(e) => {
                e.stopPropagation()
                navigate(
                  `/stock-ledger?warehouse_id=${item.warehouse_id}&product_id=${item.product_id}&sku=${encodeURIComponent(item.product_sku)}`,
                )
              }}
            >
              <History className="h-3.5 w-3.5" />
            </Button>
          </div>
        </TableCell>
        {showBatchColumns && (
          <>
            <TableCell>
              {item.batch_no ? (
                <Link
                  to={`/inventory/lot-movements?product_id=${item.product_id}&batch_no=${encodeURIComponent(item.batch_no)}${item.expiry_date ? `&expiry_date=${item.expiry_date}` : ''}&sku=${encodeURIComponent(item.product_sku)}`}
                  onClick={(e) => e.stopPropagation()}
                  className="inline-flex items-center px-2 py-0.5 rounded-full bg-primary/10 text-primary text-xs font-mono font-medium hover:underline"
                  title={t('erpDocs.inventory.viewLotHistory')}
                >
                  {item.batch_no}
                </Link>
              ) : (
                <span className="text-muted-foreground/50">—</span>
              )}
            </TableCell>
            <TableCell>
              {item.expiry_date ? (
                <ExpiryDateBadge date={item.expiry_date} />
              ) : (
                <span className="text-muted-foreground/50">—</span>
              )}
            </TableCell>
          </>
        )}
        <TableCell className="text-right font-bold text-primary">
          {formatNumber(item.qty_on_hand, 0)}
        </TableCell>
        <TableCell>
          <span className="text-xs px-1.5 py-0.5 border rounded-md bg-background">
            {formatUom(item.base_uom)}
          </span>
        </TableCell>
        <TableCell className="text-right text-muted-foreground hidden md:table-cell">
          {item.avg_cost && !isMissingCost(item) ? formatCurrency(item.avg_cost) : '-'}
        </TableCell>
        <TableCell className="text-right font-medium hidden md:table-cell">
          {item.avg_cost && !isMissingCost(item)
            ? formatCurrency(parseFloat(item.qty_on_hand) * parseFloat(item.avg_cost))
            : t('reportsPages.costSummary.noCost')}
        </TableCell>
        <TableCell className="text-right hidden md:table-cell">
          {item.safety_stock ? (
            <span title={isLowStock ? t('erpDocs.inventory.row.companyLowStock') : undefined} className={cn(
              "px-2 py-0.5 rounded text-xs",
              isLowStock
                ? "bg-destructive/10 text-destructive font-bold"
                : "text-muted-foreground"
            )}>
              {formatNumber(item.safety_stock, 0)}
            </span>
          ) : '-'}
        </TableCell>
        <TableCell className="text-sm text-muted-foreground/60 italic hidden lg:table-cell">
          {item.last_updated_at ? formatDate(item.last_updated_at) : '-'}
        </TableCell>
      </TableRow>

      {isOverviewMode && isExpanded && (
        <BatchDetailRows
          warehouseId={item.warehouse_id}
          productId={item.product_id}
          batchFilter={batchFilter}
          colSpan={colCount}
        />
      )}
    </>
  )
}
