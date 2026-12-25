import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { CostSummaryReport } from '@/lib/api'
import { cn, formatNumber } from '@/lib/utils'
import { useTableSort } from '@/hooks/useTableSort'
import { Button } from '@/components/ui/button'
import { PageHeader } from '@/components/ui/page-header'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { SortableTableHead } from '@/components/ui/sortable-table-head'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import {
  Table,
  TableBody,
  TableCell,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { AlertTriangle, Download, DollarSign, Package } from 'lucide-react'
import { TableSkeleton } from '@/components/ui/table-skeleton'
import { countProducts, isMissingCost, summarizeByWarehouse } from './inventoryValue'

export function CostSummaryReportPage() {
  const { t } = useTranslation()
  const { data: report, isLoading } = useQuery<CostSummaryReport[]>({
    queryKey: ['report-cost-summary'],
    queryFn: async () => {
      const response = await api.get<CostSummaryReport[]>('/reports/cost-summary')
      return response.data
    },
  })

  const [onlyMissing, setOnlyMissing] = useState(false)
  const missing = report?.filter(isMissingCost) ?? []
  const missingCount = countProducts(missing)
  const { sortedData, sort, toggleSort } = useTableSort(onlyMissing ? missing : report)
  const warehouses = summarizeByWarehouse(report ?? [])

  const totalValue = report?.reduce((sum, r) => sum + parseFloat(r.total_value || '0'), 0) || 0

  const exportToCSV = () => {
    if (!report) return

    const headers = ['倉庫代碼', '倉庫名稱', '產品代碼', '產品名稱', '類別', '庫存量', '平均成本', '庫存價值']
    const rows = report.map(r => [
      r.warehouse_code,
      r.warehouse_name,
      r.product_sku,
      r.product_name,
      r.category_name || '',
      r.qty_on_hand,
      r.avg_cost || '',
      r.total_value || '',
    ])

    const csvContent = [headers, ...rows]
      .map(row => row.map(cell => `"${cell}"`).join(','))
      .join('\n')

    const blob = new Blob(['\ufeff' + csvContent], { type: 'text/csv;charset=utf-8;' })
    const link = document.createElement('a')
    link.href = URL.createObjectURL(blob)
    link.download = `cost_summary_${new Date().toISOString().split('T')[0]}.csv`
    link.click()
  }

  return (
    <div className="space-y-6">
      <PageHeader
        title={t('reportsPages.costSummary.title')}
        description={t('reportsPages.costSummary.description')}
        actions={
          <Button size="sm" onClick={exportToCSV} disabled={!report?.length}>
            <Download className="mr-2 h-4 w-4" />
            {t('reportsPages.shared.exportCsv')}
          </Button>
        }
      />

      {/* Summary Cards */}
      <div className="grid gap-4 md:grid-cols-3">
        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">{t('reportsPages.costSummary.totalInventoryValue')}</CardTitle>
            <DollarSign className="h-4 w-4 text-status-success-text" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">${formatNumber(totalValue, 2)}</div>
          </CardContent>
        </Card>
        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">{t('reportsPages.costSummary.itemCount')}</CardTitle>
            <Package className="h-4 w-4 text-primary" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">{countProducts(report ?? [])}</div>
          </CardContent>
        </Card>
        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">{t('reportsPages.costSummary.missingCostCount')}</CardTitle>
            <AlertTriangle className="h-4 w-4 text-status-warning-text" />
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">{missingCount}</div>
          </CardContent>
        </Card>
      </div>

      {missingCount > 0 && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-status-warning-border bg-status-warning-bg px-4 py-2.5 text-sm text-status-warning-text">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          <span className="flex-1">{t('reportsPages.costSummary.missingCostHint', { count: missingCount })}</span>
          <Button variant="outline" size="sm" onClick={() => setOnlyMissing((v) => !v)}>
            {t(onlyMissing ? 'reportsPages.costSummary.showAll' : 'reportsPages.costSummary.showMissing')}
          </Button>
        </div>
      )}

      {warehouses.length > 0 && (
        <Card>
          <CardHeader className="pb-2">
            <CardTitle className="text-sm font-medium">{t('reportsPages.costSummary.byWarehouse')}</CardTitle>
          </CardHeader>
          <CardContent>
            <ul className="divide-y">
              {warehouses.map((w) => (
                <li key={w.warehouse_id} className="flex items-baseline gap-4 py-2 text-sm">
                  <span className="font-medium">{w.warehouse_name}</span>
                  <span className="ml-auto text-muted-foreground">
                    {t('reportsPages.costSummary.warehouseItems', { count: w.itemCount })}
                  </span>
                  <span className="w-32 text-right font-medium tabular-nums">${formatNumber(w.value, 2)}</span>
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      )}

      <div className="rounded-lg border bg-card overflow-hidden">
        <Table>
          <TableHeader>
            <TableRow className="bg-muted/50 hover:bg-muted/50">
              <SortableTableHead sortKey="warehouse_name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('reportsPages.shared.warehouse')}</SortableTableHead>
              <SortableTableHead sortKey="product_sku" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('reportsPages.shared.productCode')}</SortableTableHead>
              <SortableTableHead sortKey="product_name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('reportsPages.shared.productName')}</SortableTableHead>
              <SortableTableHead sortKey="category_name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('reportsPages.shared.category')}</SortableTableHead>
              <SortableTableHead sortKey="qty_on_hand" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} className="text-right">{t('reportsPages.shared.qtyOnHand')}</SortableTableHead>
              <SortableTableHead sortKey="avg_cost" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} className="text-right">{t('reportsPages.shared.avgCost')}</SortableTableHead>
              <SortableTableHead sortKey="total_value" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} className="text-right">{t('reportsPages.shared.inventoryValue')}</SortableTableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {isLoading ? (
              <TableRow>
                <TableCell colSpan={7} className="p-0">
                  <TableSkeleton rows={8} cols={7} />
                </TableCell>
              </TableRow>
            ) : sortedData && sortedData.length > 0 ? (
              sortedData.map((row) => (
                <TableRow key={`${row.warehouse_id}-${row.product_id}`}>
                  <TableCell>
                    <div>
                      <div className="font-medium">{row.warehouse_name}</div>
                      <div className="text-xs text-muted-foreground">{row.warehouse_code}</div>
                    </div>
                  </TableCell>
                  <TableCell className="font-mono text-sm">{row.product_sku}</TableCell>
                  <TableCell>{row.product_name}</TableCell>
                  <TableCell>{row.category_name || '-'}</TableCell>
                  <TableCell className="text-right font-medium">
                    {formatNumber(row.qty_on_hand, 0)}
                  </TableCell>
                  <TableCell className="text-right">
                    {row.avg_cost ? `$${formatNumber(row.avg_cost, 2)}` : '-'}
                  </TableCell>
                  <TableCell className={cn('text-right font-medium', isMissingCost(row) ? 'text-status-warning-text' : 'text-status-success-text')}>
                    {isMissingCost(row) ? t('reportsPages.costSummary.noCost') : `$${formatNumber(row.total_value ?? 0, 2)}`}
                  </TableCell>
                </TableRow>
              ))
            ) : (
              <TableEmptyRow colSpan={7} icon={DollarSign} title={t('reportsPages.costSummary.emptyTitle')} />
            )}
          </TableBody>
        </Table>
      </div>
    </div>
  )
}
