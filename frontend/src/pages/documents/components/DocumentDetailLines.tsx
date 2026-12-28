import { useTranslation } from 'react-i18next'
import type { Document } from '@/lib/api'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { SortableTableHead } from '@/components/ui/sortable-table-head'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import type { SortState } from '@/hooks/useTableSort'
import { formatCurrency, formatDate, formatNumber, formatUom } from '@/lib/utils'

interface DocumentDetailLinesProps {
  /** 已依目前排序排好的明細 */
  lines: Document['lines']
  sort: SortState
  onSort: (column: string) => void
}

/** 單據明細：寬版為可排序的表格，窄版為清單 */
export function DocumentDetailLines({ lines, sort, onSort }: DocumentDetailLinesProps) {
  const { t } = useTranslation()
  const sortProps = { currentSort: sort.column, currentDirection: sort.direction, onSort }
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('erpDocs.shared.docLines')}</CardTitle>
      </CardHeader>
      <CardContent>
        <div className="@container">
          <div className="hidden @[600px]:block overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow>
                  <SortableTableHead className="w-16" sortKey="line_no" {...sortProps}>{t('erpDocs.shared.lineNo')}</SortableTableHead>
                  <SortableTableHead sortKey="product_name" {...sortProps}>{t('erpDocs.shared.item')}</SortableTableHead>
                  <SortableTableHead className="text-right" sortKey="qty" {...sortProps}>{t('erpDocs.shared.quantity')}</SortableTableHead>
                  <SortableTableHead sortKey="uom" {...sortProps}>{t('erpDocs.shared.unit')}</SortableTableHead>
                  <SortableTableHead className="text-right hidden @[750px]:table-cell" sortKey="unit_price" {...sortProps}>{t('erpDocs.shared.unitPrice')}</SortableTableHead>
                  <TableHead className="text-right hidden @[750px]:table-cell">{t('erpDocs.shared.amount')}</TableHead>
                  <SortableTableHead className="hidden @[900px]:table-cell" sortKey="batch_no" {...sortProps}>{t('erpDocs.shared.batchNo')}</SortableTableHead>
                  <SortableTableHead className="hidden @[900px]:table-cell" sortKey="expiry_date" {...sortProps}>{t('erpDocs.shared.expiryDate')}</SortableTableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {lines.map((line) => (
                  <TableRow key={line.id}>
                    <TableCell>{line.line_no}</TableCell>
                    <TableCell>
                      <div>
                        <div className="font-medium">{line.product_name}</div>
                        <div className="text-xs text-muted-foreground">{line.product_sku}</div>
                        {line.remark && <div className="text-xs text-muted-foreground">{t('erpDocs.shared.remark')}：{line.remark}</div>}
                      </div>
                    </TableCell>
                    <TableCell className="text-right">{formatNumber(line.qty, 0)}</TableCell>
                    <TableCell>{formatUom(line.uom)}</TableCell>
                    <TableCell className="text-right hidden @[750px]:table-cell">
                      {line.unit_price ? formatCurrency(line.unit_price) : '-'}
                    </TableCell>
                    <TableCell className="text-right hidden @[750px]:table-cell">
                      {line.unit_price
                        ? formatCurrency(parseFloat(line.qty) * parseFloat(line.unit_price))
                        : '-'}
                    </TableCell>
                    <TableCell className="hidden @[900px]:table-cell">{line.batch_no || '-'}</TableCell>
                    <TableCell className="hidden @[900px]:table-cell">{line.expiry_date ? formatDate(line.expiry_date) : '-'}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>

          <div className="@[600px]:hidden divide-y">
            {lines.map((line) => (
              <div key={line.id} className="p-3 space-y-1">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex-1 min-w-0">
                    <div className="flex items-baseline gap-2">
                      <span className="text-xs text-muted-foreground">#{line.line_no}</span>
                      <span className="font-medium break-words">{line.product_name}</span>
                    </div>
                    <div className="text-xs text-muted-foreground">{line.product_sku}</div>
                  </div>
                  <div className="text-right shrink-0">
                    <div className="font-medium">{formatNumber(line.qty, 0)} {formatUom(line.uom)}</div>
                    {line.unit_price && (
                      <div className="text-xs text-muted-foreground">
                        {formatCurrency(parseFloat(line.qty) * parseFloat(line.unit_price))}
                      </div>
                    )}
                  </div>
                </div>
                {(line.batch_no || line.expiry_date) && (
                  <div className="text-xs text-muted-foreground">
                    {line.batch_no && t('erpDocs.documents.detail.batchColon', { value: line.batch_no })}
                    {line.batch_no && line.expiry_date && ' · '}
                    {line.expiry_date && t('erpDocs.documents.detail.expiryColon', { value: formatDate(line.expiry_date) })}
                  </div>
                )}
                {line.remark && <div className="text-xs text-muted-foreground">{t('erpDocs.shared.remark')}：{line.remark}</div>}
              </div>
            ))}
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
