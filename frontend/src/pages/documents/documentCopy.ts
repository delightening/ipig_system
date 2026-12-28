import type { Document } from '@/lib/api'

/** 「複製單據」把內容放進 sessionStorage，新增頁（?copy=true）再讀出來 */
export function storeDocumentCopy(document: Document) {
  const copyData = {
    doc_type: document.doc_type,
    warehouse_id: document.warehouse_id || '',
    warehouse_from_id: document.warehouse_from_id || '',
    warehouse_to_id: document.warehouse_to_id || '',
    partner_id: document.partner_id || '',
    protocol_id: document.protocol_id || '',
    remark: document.remark || '',
    lines: document.lines.map((line) => ({
      product_id: line.product_id,
      product_name: line.product_name,
      product_sku: line.product_sku,
      // 單位下拉的選項來源，與 useDocumentForm 載入既有單據時的 mapping 同源。
      // 少了這兩個欄位，複製出來的單據 buildUomOptions 只剩當前 uom 一個選項，
      // isUomReadOnly 會把該行判成唯讀 —— 複製後就再也改不了單位。
      base_uom: line.product_base_uom,
      alt_uoms: line.product_alt_uoms,
      qty: line.qty,
      uom: line.uom,
      unit_price: line.unit_price || '',
      batch_no: line.batch_no || '',
      expiry_date: line.expiry_date || '',
      remark: line.remark || '',
    })),
  }
  sessionStorage.setItem('document_copy_data', JSON.stringify(copyData))
}
