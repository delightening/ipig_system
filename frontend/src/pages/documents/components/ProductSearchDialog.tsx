/**
 * 品項搜尋 Dialog — 支援全品項、庫存模式、PO 待入庫三種模式
 */
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { Product, DocType, PoReceiptStatus, PoReceiptItem } from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Search } from 'lucide-react'
import { formatNumber, formatUom } from '@/lib/utils'
import { useTableSort } from '@/hooks/useTableSort'
import { SortableTableHead } from '@/components/ui/sortable-table-head'
import { useSkuCategories } from '@/hooks/useSkuCategories'
import type { InventoryOnHand } from '@/types'

/** 庫存查詢結果（/inventory/on-hand 回傳可能包含 category_code） */
interface StockBalanceItem extends InventoryOnHand {
  category_code?: string
}

/** 品項選擇時附帶的額外資料 */
export interface ProductSelectExtraData {
  batch_no?: string
  expiry_date?: string
  storage_location_id?: string
  /** 存貨列來源倉（SO 跨倉：無儲位的「未分配」列也能正確帶倉） */
  warehouse_id?: string
  unit_price?: number
  remaining_qty?: number
  /** 剩餘數量與單價所用的單位（採購單那一行的單位） */
  uom?: string
  sourceIacuc?: string
}

interface ProductSearchDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  docType: DocType
  /** 目標倉庫（庫存模式用） */
  targetWarehouseId?: string
  /** 批次套用儲位：庫存模式下用來過濾品項清單 */
  filterStorageLocationId?: string
  /** 是否為 PO 關聯的 GRN */
  isPoLinkedGrn: boolean
  /** PO 入庫狀態資料 */
  poReceiptStatus?: PoReceiptStatus
  /** 搜尋文字 */
  productSearch: string
  setProductSearch: (v: string) => void
  /** 品類篩選 */
  categoryCode?: string
  setCategoryCode: (code: string | undefined) => void
  /** 全品項清單（非庫存模式用） */
  products: Product[] | undefined
  /** 選擇品項回呼 */
  onSelect: (product: Product, extraData?: ProductSelectExtraData) => void
  /** 調整單模式：add=新增品項, modify=修改現有庫存 */
  adjMode?: 'add' | 'modify'
}

export function ProductSearchDialog({
  open,
  onOpenChange,
  docType,
  targetWarehouseId,
  filterStorageLocationId,
  isPoLinkedGrn,
  poReceiptStatus,
  productSearch,
  setProductSearch,
  categoryCode,
  setCategoryCode,
  products,
  onSelect,
  adjMode,
}: ProductSearchDialogProps) {
  const { t } = useTranslation()
  const { categories } = useSkuCategories({ enabled: open })
  const { sortedData: sortedProducts, sort, toggleSort } = useTableSort(products)
  // ADJ「新增」模式使用產品目錄（手動輸入批號效期），「修改」模式使用庫存清單
  const isStockBasedDoc = docType === 'ADJ'
    ? adjMode === 'modify'
    : ['SO', 'PR', 'TR', 'STK'].includes(docType)
  // SO 跨倉（#1004）：未選預設倉庫時列出全倉存貨（附倉庫欄）；其他單據仍需倉庫。
  const isCrossWarehouse = docType === 'SO' && !targetWarehouseId
  const stockQueryEnabled = isStockBasedDoc && (!!targetWarehouseId || isCrossWarehouse)

  const { data: stockBalances, isLoading: isStockLoading } = useQuery({
    queryKey: ['stock-balances', targetWarehouseId || 'all', filterStorageLocationId, productSearch, isCrossWarehouse],
    queryFn: async () => {
      if (!targetWarehouseId && !isCrossWarehouse) return []
      const params = new URLSearchParams()
      if (targetWarehouseId) params.append('warehouse_id', targetWarehouseId)
      if (filterStorageLocationId) params.append('storage_location_id', filterStorageLocationId)
      if (productSearch) params.append('keyword', productSearch)
      const res = await api.get<StockBalanceItem[]>(`/inventory/on-hand?${params.toString()}`)
      return res.data
    },
    enabled: open && stockQueryEnabled,
    staleTime: 30000,
  })

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent size="lg">
        <DialogHeader>
          <DialogTitle>{isPoLinkedGrn ? t('erpDocs.documents.productSearch.titlePending') : t('erpDocs.shared.selectItem')}</DialogTitle>
          <DialogDescription>
            {isPoLinkedGrn
              ? t('erpDocs.documents.productSearch.descPending', { poNo: poReceiptStatus?.po_no ?? '' })
              : t('erpDocs.documents.productSearch.descDefault')}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-4">
          <div className="relative">
            <Search className="absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              placeholder={t('erpDocs.documents.productSearch.searchPlaceholder')}
              value={productSearch}
              onChange={(e) => setProductSearch(e.target.value)}
              className="pl-9"
              autoFocus
            />
          </div>

          {categories && categories.length > 0 && (
            <Tabs
              value={categoryCode || 'all'}
              onValueChange={(v) => setCategoryCode(v === 'all' ? undefined : v)}
            >
              <TabsList className="grid w-full grid-cols-4 md:grid-cols-7 h-auto p-1 flex-wrap">
                <TabsTrigger value="all" className="text-xs py-1">{t('erpDocs.documents.productSearch.all')}</TabsTrigger>
                {categories.map((cat) => (
                  <TabsTrigger key={cat.code} value={cat.code} className="text-xs py-1">
                    {cat.name}
                  </TabsTrigger>
                ))}
              </TabsList>
            </Tabs>
          )}

          <div className="max-h-[400px] overflow-y-auto @container">
            <Table>
              <TableHeader>
                <TableRow>
                  {isPoLinkedGrn ? (
                    <>
                      <TableHead>{t('erpDocs.shared.item')}</TableHead>
                      <TableHead className="hidden @[500px]:table-cell">{t('erpDocs.shared.unit')}</TableHead>
                      <TableHead className="text-right hidden @[400px]:table-cell">{t('erpDocs.shared.unitPrice')}</TableHead>
                      <TableHead className="text-right">{t('erpDocs.shared.quantity')}</TableHead>
                      <TableHead />
                    </>
                  ) : stockQueryEnabled ? (
                    <>
                      <TableHead>{t('erpDocs.shared.item')}</TableHead>
                      <TableHead>{t('erpDocs.shared.batchExpiry')}</TableHead>
                      {isCrossWarehouse && <TableHead>{t('erpDocs.shared.warehouse')}</TableHead>}
                      <TableHead>{t('erpDocs.shared.storageLocation')}</TableHead>
                      <TableHead className="text-right">{t('erpDocs.documents.productSearch.stockQty')}</TableHead>
                      <TableHead />
                    </>
                  ) : (
                    <>
                      <SortableTableHead className="hidden @[500px]:table-cell" sortKey="sku" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>SKU</SortableTableHead>
                      <SortableTableHead sortKey="name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('erpDocs.shared.itemName')}</SortableTableHead>
                      <SortableTableHead className="hidden @[600px]:table-cell" sortKey="spec" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('erpDocs.documents.productSearch.spec')}</SortableTableHead>
                      <SortableTableHead className="hidden @[450px]:table-cell" sortKey="base_uom" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>{t('erpDocs.shared.unit')}</SortableTableHead>
                      <TableHead />
                    </>
                  )}
                </TableRow>
              </TableHeader>
              <TableBody>
                {isPoLinkedGrn ? (
                  <PoItemRows
                    items={poReceiptStatus?.items ?? []}
                    search={productSearch}
                    onSelect={onSelect}
                  />
                ) : stockQueryEnabled ? (
                  <StockItemRows
                    items={stockBalances ?? []}
                    categoryCode={categoryCode}
                    isLoading={isStockLoading}
                    showWarehouse={isCrossWarehouse}
                    onSelect={onSelect}
                  />
                ) : (
                  <ProductItemRows products={sortedProducts ?? products} onSelect={onSelect} />
                )}
              </TableBody>
            </Table>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}

// --- Sub row renderers ---

function PoItemRows({
  items,
  search,
  onSelect,
}: {
  items: PoReceiptItem[]
  search: string
  onSelect: (product: Product, extra?: ProductSelectExtraData) => void
}) {
  const { t } = useTranslation()
  const filtered = items.filter(
    (item) => item.remaining_qty > 0 && (
      item.product_name.includes(search) || item.product_sku.includes(search) || item.product_id.includes(search)
    )
  )
  return (
    <>
      {filtered.map((item) => (
        <TableRow
          key={item.product_id}
          className="cursor-pointer hover:bg-muted"
          onClick={() =>
            onSelect(
              { id: item.product_id, sku: item.product_sku, name: item.product_name, base_uom: item.base_uom } as Product,
              { unit_price: item.unit_price ?? 0, remaining_qty: item.remaining_qty, uom: item.uom }
            )
          }
        >
          <TableCell>
            <div className="font-mono text-xs">{item.product_sku}</div>
            <div className="font-medium">{item.product_name}</div>
            <div className="@[400px]:hidden text-xs text-muted-foreground">
              {formatUom(item.uom || item.base_uom)}
              {item.unit_price != null && ` · $${formatNumber(item.unit_price, 2)}`}
            </div>
          </TableCell>
          <TableCell className="text-sm hidden @[500px]:table-cell">{formatUom(item.uom || item.base_uom)}</TableCell>
          <TableCell className="text-right text-sm hidden @[400px]:table-cell">
            {item.unit_price != null ? `$${formatNumber(item.unit_price, 2)}` : '-'}
          </TableCell>
          <TableCell className="text-right">
            <div className="text-xs">{t('erpDocs.documents.productSearch.ordered', { qty: formatNumber(item.ordered_qty, 0) })}</div>
            <div className="text-xs text-muted-foreground">{t('erpDocs.documents.productSearch.received', { qty: formatNumber(item.received_qty, 0) })}</div>
            <div className="text-sm font-bold text-primary">{t('erpDocs.documents.productSearch.remaining', { qty: formatNumber(item.remaining_qty, 0) })}</div>
          </TableCell>
          <TableCell>
            <Button size="sm" variant="outline">{t('erpDocs.shared.select')}</Button>
          </TableCell>
        </TableRow>
      ))}
    </>
  )
}

function StockItemRows({
  items,
  categoryCode,
  isLoading,
  showWarehouse,
  onSelect,
}: {
  items: StockBalanceItem[]
  categoryCode?: string
  isLoading: boolean
  /** SO 跨倉模式：多倉列出時附倉庫欄 */
  showWarehouse?: boolean
  onSelect: (product: Product, extra?: ProductSelectExtraData) => void
}) {
  const { t } = useTranslation()
  const filtered = items.filter((item) => !categoryCode || item.category_code === categoryCode)
  return (
    <>
      {filtered.map((item) => (
        <TableRow
          key={`${item.warehouse_id}-${item.product_id}-${item.batch_no}-${item.storage_location_id}`}
          className="cursor-pointer hover:bg-muted"
          onClick={() =>
            onSelect(
              // alt_uoms 必須帶：明細行的單位下拉 = [base_uom, ...alt_uoms]，漏帶的話
              // 只剩基本單位、單位欄被顯示成純文字，使用者選不到「盒」。
              { id: item.product_id, sku: item.product_sku, name: item.product_name, base_uom: item.base_uom, alt_uoms: item.alt_uoms ?? [] } as Product,
              {
                batch_no: item.batch_no,
                expiry_date: item.expiry_date,
                storage_location_id: item.storage_location_id,
                warehouse_id: item.warehouse_id,
              }
            )
          }
        >
          <TableCell>
            <div className="font-mono text-xs">{item.product_sku}</div>
            <div className="font-medium">{item.product_name}</div>
          </TableCell>
          <TableCell>
            <div className="text-xs font-semibold">{item.batch_no || t('erpDocs.shared.noBatch')}</div>
            <div className="text-[10px] text-muted-foreground">{item.expiry_date || t('erpDocs.shared.noExpiry')}</div>
          </TableCell>
          {showWarehouse && (
            <TableCell className="text-xs">{item.warehouse_name}</TableCell>
          )}
          <TableCell className="text-xs text-muted-foreground">
            {item.storage_location_name || t('erpDocs.shared.unspecified')}
          </TableCell>
          <TableCell className="text-right">
            <div className="font-bold text-primary">{formatNumber(parseFloat(item.qty_on_hand) || 0, 0)}</div>
            <div className="text-[10px]">{formatUom(item.base_uom)}</div>
          </TableCell>
          <TableCell>
            <Button size="sm" variant="outline">{t('erpDocs.shared.select')}</Button>
          </TableCell>
        </TableRow>
      ))}
      {!isLoading && filtered.length === 0 && (
        <TableRow>
          <TableCell colSpan={showWarehouse ? 6 : 5} className="text-center py-4 text-muted-foreground text-sm">
            {showWarehouse ? t('erpDocs.documents.productSearch.noStock') : t('erpDocs.documents.productSearch.noStockInWarehouse')}
          </TableCell>
        </TableRow>
      )}
    </>
  )
}

function ProductItemRows({
  products,
  onSelect,
}: {
  products: Product[] | undefined
  onSelect: (product: Product) => void
}) {
  const { t } = useTranslation()
  return (
    <>
      {products?.slice(0, 20).map((product) => (
        <TableRow
          key={product.id}
          className="cursor-pointer hover:bg-muted"
          onClick={() => onSelect(product)}
        >
          <TableCell className="font-mono text-xs hidden @[500px]:table-cell">{product.sku}</TableCell>
          <TableCell className="font-medium">
            <div className="@[500px]:hidden font-mono text-[10px] text-muted-foreground">{product.sku}</div>
            {product.name}
            <div className="@[450px]:hidden text-xs text-muted-foreground">
              {product.spec && `${product.spec} · `}
              {formatUom(product.base_uom)}
            </div>
          </TableCell>
          <TableCell className="hidden @[600px]:table-cell">{product.spec || '-'}</TableCell>
          <TableCell className="hidden @[450px]:table-cell">{formatUom(product.base_uom)}</TableCell>
          <TableCell>
            <Button size="sm" variant="outline">{t('erpDocs.shared.select')}</Button>
          </TableCell>
        </TableRow>
      ))}
    </>
  )
}
