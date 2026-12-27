import { useTranslation } from 'react-i18next'

import type { ImportReviewComment } from '@/lib/api/protocol'
import { Repeater } from '@/components/ui/repeater'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { Label } from '@/components/ui/label'

/** ISO 時間 → datetime-local 欄位值（使用者當地時間） */
function toLocalInput(iso: string | null | undefined): string {
  if (!iso) return ''
  const d = new Date(iso)
  return new Date(d.getTime() - d.getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
}

function fromLocalInput(value: string): string | null {
  return value ? new Date(value).toISOString() : null
}

/** 補登：一組「審查意見 + 申請人回覆」可重複列（執秘 / 委員一審 / 委員二審共用） */
export function CommentRows({
  value,
  onChange,
  addLabel,
}: {
  value: ImportReviewComment[]
  onChange: (v: ImportReviewComment[]) => void
  addLabel: string
}) {
  const { t } = useTranslation()
  return (
    <Repeater<ImportReviewComment>
      value={value}
      onChange={onChange}
      defaultItem={() => ({ content: '', reply: '', section_no: '' })}
      addLabel={addLabel}
      maxItems={30}
      renderItem={(item, _idx, onItemChange) => (
        <div className="grid gap-2 rounded-md border p-3">
          <div className="grid gap-1">
            <Label className="text-sm font-normal text-muted-foreground">{t('protocolPages.importReview.commentRows.sectionNo')}</Label>
            <Input
              value={item.section_no ?? ''}
              onChange={(e) => onItemChange({ ...item, section_no: e.target.value })}
              placeholder={t('protocolPages.importReview.commentRows.sectionNoPlaceholder')}
              className="max-w-[12rem]"
            />
          </div>
          <div className="grid gap-1">
            <Label className="text-sm font-normal text-muted-foreground">{t('protocolPages.shared.reviewComment')}</Label>
            <Textarea
              rows={2}
              value={item.content}
              onChange={(e) => onItemChange({ ...item, content: e.target.value })}
              placeholder={t('protocolPages.importReview.commentRows.contentPlaceholder')}
            />
            <Input
              type="datetime-local"
              aria-label={t('protocolPages.importReview.commentRows.commentedAt')}
              title={t('protocolPages.importReview.commentRows.commentedAt')}
              value={toLocalInput(item.commented_at)}
              onChange={(e) => onItemChange({ ...item, commented_at: fromLocalInput(e.target.value) })}
              className="max-w-[14rem]"
            />
          </div>
          <div className="grid gap-1">
            <Label className="text-sm font-normal text-muted-foreground">{t('protocolPages.importReview.commentRows.reply')}</Label>
            <Textarea
              rows={2}
              value={item.reply ?? ''}
              onChange={(e) => onItemChange({ ...item, reply: e.target.value })}
              placeholder={t('protocolPages.importReview.commentRows.replyPlaceholder')}
            />
            <Input
              type="datetime-local"
              aria-label={t('protocolPages.importReview.commentRows.repliedAt')}
              title={t('protocolPages.importReview.commentRows.repliedAt')}
              value={toLocalInput(item.replied_at)}
              onChange={(e) => onItemChange({ ...item, replied_at: fromLocalInput(e.target.value) })}
              className="max-w-[14rem]"
            />
          </div>
        </div>
      )}
    />
  )
}
