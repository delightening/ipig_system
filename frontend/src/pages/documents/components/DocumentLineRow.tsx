import { TableCell, TableRow } from '@/components/ui/table'
import { formatNumber } from '@/lib/utils'
import { useShelfFields } from '../hooks/useShelfFields'
import { lineTracking } from '../lineTracking'
import {
  BatchInput,
  ExpiredReasonField,
  ExpiryInput,
  QtyInput,
  RemoveLineButton,
  SelectItemButton,
  UnitPriceInput,
  UomSelect,
  type DocumentLineProps,
} from './documentLineFields'

const NOT_TRACKED = <span className="text-muted-foreground text-center block">-</span>

/** 明細的一行（寬版表格） */
export function DocumentLineRow(props: DocumentLineProps) {
  const { line, index, docType, showPriceColumns, lineAmounts, updateLineField, products } = props
  const { showExpiry, showBatch } = lineTracking(line, products)
  const shelfFields = useShelfFields(props)

  return (
    <TableRow>
      <TableCell className="text-center">{index + 1}</TableCell>
      <TableCell>
        {line.product_id ? (
          <div>
            <div className="font-medium">{line.product_name}</div>
            <div className="text-xs text-muted-foreground">{line.product_sku}</div>
          </div>
        ) : (
          <SelectItemButton line={line} onOpenSearch={props.onOpenSearch} />
        )}
        <ExpiredReasonField line={line} docType={docType} updateLineField={updateLineField} />
      </TableCell>
      <TableCell>
        <QtyInput {...props} />
      </TableCell>
      <TableCell>
        <UomSelect line={line} updateLineField={updateLineField} />
      </TableCell>
      {showPriceColumns && (
        <>
          <TableCell>
            <UnitPriceInput {...props} />
          </TableCell>
          <TableCell className="text-right font-medium">
            ${formatNumber(lineAmounts[line.id] || 0, 2)}
          </TableCell>
        </>
      )}
      {shelfFields.map(({ label, control }) => (
        <TableCell key={label}>{control}</TableCell>
      ))}
      <TableCell>{showExpiry ? <ExpiryInput {...props} /> : NOT_TRACKED}</TableCell>
      <TableCell>{showBatch ? <BatchInput {...props} /> : NOT_TRACKED}</TableCell>
      <TableCell>
        <RemoveLineButton line={line} onRemoveLine={props.onRemoveLine} />
      </TableCell>
    </TableRow>
  )
}
