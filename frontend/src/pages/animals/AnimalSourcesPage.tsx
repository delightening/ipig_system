import { useState } from 'react'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { useForm } from 'react-hook-form'
import { useTranslation } from 'react-i18next'
import api, { deleteResource, AnimalSource } from '@/lib/api'
import { useTableSort } from '@/hooks/useTableSort'
import { Button } from '@/components/ui/button'
import { PageHeader } from '@/components/ui/page-header'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { TableSkeleton } from '@/components/ui/table-skeleton'
import { SortableTableHead } from '@/components/ui/sortable-table-head'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { StatusBadge } from '@/components/ui/status-badge'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'

// R57-2: 改 React Hook Form 原生 validation rules（避開 Zod 4 CSP eval probe）
type AnimalSourceFormData = {
  code: string
  name: string
  address: string
  contact: string
  phone: string
  phone_ext: string
  is_active: boolean
  sort_order: number
}
import {
  Plus,
  Edit2,
  Trash2,
  Loader2,
  Building2,
  Phone,
  User,
  MapPin,
} from 'lucide-react'
import { useAuthIsGuest, useAuthHasPermission } from '@/stores/auth'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { GuestHide } from '@/components/ui/guest-hide'
import { Can } from '@/components/auth'
import { PERMISSIONS } from '@/lib/permissions.generated'

const defaultFormValues: AnimalSourceFormData = {
  code: '',
  name: '',
  address: '',
  contact: '',
  phone: '',
  phone_ext: '',
  is_active: true,
  sort_order: 0,
}

export function AnimalSourcesPage() {
  const { t } = useTranslation()
  const isGuest = useAuthIsGuest()
  const canManageSource = useAuthHasPermission()(PERMISSIONS.ANIMAL_SOURCE_MANAGE)
  const queryClient = useQueryClient()
  const { dialogState, confirm } = useConfirmDialog()

  const [showDialog, setShowDialog] = useState(false)
  const [editingSource, setEditingSource] = useState<AnimalSource | null>(null)
  const { register, handleSubmit: rhfHandleSubmit, reset, setValue, watch, formState: { errors } } = useForm<AnimalSourceFormData>({
    defaultValues: defaultFormValues,
  })
  const isActiveValue = watch('is_active')

  // Query sources
  const { data: sources, isLoading } = useQuery({
    queryKey: ['animal-sources'],
    queryFn: async () => {
      const res = await api.get<AnimalSource[]>('/animal-sources')
      return res.data
    },
    staleTime: 600_000,
  })

  const { sortedData: sortedSources, sort, toggleSort } = useTableSort(sources)

  // Create mutation
  const createMutation = useMutation({
    mutationFn: async (data: AnimalSourceFormData) => {
      // 新來源一律啟用，後端不收 is_active
      const { is_active: _isActive, ...payload } = data
      return api.post('/animal-sources', payload)
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['animal-sources'] })
      toast({ title: t('common.success'), description: t('animalPages.sources.toast.created') })
      handleCloseDialog()
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalPages.shared.addFailed')),
        variant: 'destructive',
      })
    },
  })

  // Update mutation
  const updateMutation = useMutation({
    mutationFn: async ({ id, data }: { id: string; data: AnimalSourceFormData }) => {
      // 代碼建立後不可更改
      const { code: _code, ...payload } = data
      return api.put(`/animal-sources/${id}`, payload)
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['animal-sources'] })
      toast({ title: t('common.success'), description: t('animalPages.sources.toast.updated') })
      handleCloseDialog()
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalPages.shared.updateFailed')),
        variant: 'destructive',
      })
    },
  })

  // Delete mutation
  const deleteMutation = useMutation({
    mutationFn: async (id: string) => {
      return deleteResource(`/animal-sources/${id}`)
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['animal-sources'] })
      toast({ title: t('common.success'), description: t('animalPages.sources.toast.deleted') })
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalPages.shared.deleteFailed')),
        variant: 'destructive',
      })
    },
  })

  const handleOpenDialog = (source?: AnimalSource) => {
    if (source) {
      setEditingSource(source)
      reset({
        code: source.code,
        name: source.name,
        address: source.address || '',
        contact: source.contact || '',
        phone: source.phone || '',
        phone_ext: source.phone_ext || '',
        is_active: source.is_active,
        sort_order: source.sort_order,
      })
    } else {
      setEditingSource(null)
      reset(defaultFormValues)
    }
    setShowDialog(true)
  }

  const handleCloseDialog = () => {
    setShowDialog(false)
    setEditingSource(null)
    reset(defaultFormValues)
  }

  const onSubmit = (data: AnimalSourceFormData) => {
    if (editingSource) {
      updateMutation.mutate({ id: editingSource.id, data })
    } else {
      createMutation.mutate(data)
    }
  }

  const handleDelete = async (source: AnimalSource) => {
    const ok = await confirm({
      title: t('animalPages.sources.deleteTitle'),
      description: t('animalPages.sources.deleteConfirm', { name: source.name }),
      variant: 'destructive',
      confirmLabel: t('common.confirmDelete'),
    })
    if (ok) {
      deleteMutation.mutate(source.id)
    }
  }

  return (
    <div className="space-y-6">
      <PageHeader
        title={t('animalPages.sources.pageTitle')}
        description={t('animalPages.sources.pageDescription')}
        actions={
          <GuestHide>
            <Can permission={PERMISSIONS.ANIMAL_SOURCE_MANAGE}>
              <Button size="sm" onClick={() => handleOpenDialog()} className="gap-2 bg-primary hover:bg-primary/90">
                <Plus className="h-4 w-4" />
                {t('animalPages.sources.addSource')}
              </Button>
            </Can>
          </GuestHide>
        }
      />

      <div className="rounded-lg border bg-card overflow-hidden">
        <Table>
          <TableHeader>
            <TableRow className="bg-muted/50 hover:bg-muted/50">
              <SortableTableHead sortKey="sort_order" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.sortOrder')}
              </SortableTableHead>
              <SortableTableHead sortKey="code" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.code')}
              </SortableTableHead>
              <SortableTableHead sortKey="name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.name')}
              </SortableTableHead>
              <SortableTableHead sortKey="address" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.address')}
              </SortableTableHead>
              <SortableTableHead sortKey="contact" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.contact')}
              </SortableTableHead>
              <SortableTableHead sortKey="phone" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animalPages.sources.phone')}
              </SortableTableHead>
              <SortableTableHead sortKey="is_active" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort}>
                {t('animals.status')}
              </SortableTableHead>
              <TableHead className="text-right">{t('common.actions')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {isLoading ? (
              <TableRow>
                <TableCell colSpan={8} className="p-0">
                  <TableSkeleton rows={8} cols={8} />
                </TableCell>
              </TableRow>
            ) : sortedSources && sortedSources.length > 0 ? (
              sortedSources.map((source) => (
                <TableRow key={source.id}>
                  <TableCell>{source.sort_order}</TableCell>
                  <TableCell className="font-mono font-medium">{source.code}</TableCell>
                  <TableCell className="font-medium">{source.name}</TableCell>
                  <TableCell>
                    {source.address ? (
                      <span className="flex items-center gap-1 text-sm text-muted-foreground">
                        <MapPin className="h-3 w-3" />
                        {source.address}
                      </span>
                    ) : '-'}
                  </TableCell>
                  <TableCell>
                    {source.contact ? (
                      <span className="flex items-center gap-1 text-sm text-muted-foreground">
                        <User className="h-3 w-3" />
                        {source.contact}
                      </span>
                    ) : '-'}
                  </TableCell>
                  <TableCell>
                    {source.phone ? (
                      <span className="flex items-center gap-1 text-sm text-muted-foreground">
                        <Phone className="h-3 w-3" />
                        {source.phone}
                        {source.phone_ext ? ` #${source.phone_ext}` : ''}
                      </span>
                    ) : '-'}
                  </TableCell>
                  <TableCell>
                    <StatusBadge variant={source.is_active ? 'success' : 'neutral'}>
                      {source.is_active ? t('animalPages.sources.active') : t('animalPages.sources.inactive')}
                    </StatusBadge>
                  </TableCell>
                  <TableCell className="text-right">
                    <GuestHide>
                      <Can permission={PERMISSIONS.ANIMAL_SOURCE_MANAGE}>
                        <div className="flex items-center justify-end gap-1">
                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => handleOpenDialog(source)}
                            aria-label={t('common.edit')}
                          >
                            <Edit2 className="h-4 w-4" />
                          </Button>
                          <Button
                            variant="ghost"
                            size="icon"
                            onClick={() => handleDelete(source)}
                            disabled={deleteMutation.isPending}
                            aria-label={t('common.delete')}
                          >
                            <Trash2 className="h-4 w-4 text-destructive" />
                          </Button>
                        </div>
                      </Can>
                    </GuestHide>
                  </TableCell>
                </TableRow>
              ))
            ) : (
              <TableEmptyRow
                colSpan={8}
                icon={Building2}
                title={t('animalPages.sources.empty')}
                // TableEmptyRow 的 action 是純 prop 不是 children，包不進 <Can>；
                // 用同一個 permission 判斷即可。原本只擋 guest，沒有
                // animal.source.manage 的一般使用者仍看得到「新增第一個來源」並打得開對話框。
                action={isGuest || !canManageSource ? undefined : { label: t('animalPages.sources.addFirst'), onClick: () => handleOpenDialog(), icon: Plus }}
              />
            )}
          </TableBody>
        </Table>
      </div>

      {/* Add/Edit Dialog */}
      <Dialog open={showDialog} onOpenChange={setShowDialog}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {editingSource ? t('animalPages.sources.dialog.editTitle') : t('animalPages.sources.dialog.addTitle')}
            </DialogTitle>
            <DialogDescription>
              {editingSource ? t('animalPages.sources.dialog.editDescription') : t('animalPages.sources.dialog.addDescription')}
            </DialogDescription>
          </DialogHeader>

          <form onSubmit={rhfHandleSubmit(onSubmit)} className="space-y-4">
            <div className="grid grid-cols-2 gap-4">
              <div className="space-y-2">
                <Label htmlFor="code">{t('animalPages.sources.code')} *</Label>
                <Input
                  id="code"
                  {...register('code', { required: 'validation.required' })}
                  placeholder={t('animalPages.sources.codePlaceholder')}
                  readOnly={!!editingSource}
                  className={editingSource ? 'bg-muted' : undefined}
                />
                {errors.code && (
                  <p className="text-sm text-destructive">{t(errors.code.message ?? 'validation.required')}</p>
                )}
              </div>
              <div className="space-y-2">
                <Label htmlFor="name">{t('animalPages.sources.name')} *</Label>
                <Input
                  id="name"
                  {...register('name', { required: 'validation.required' })}
                  placeholder={t('animalPages.sources.namePlaceholder')}
                />
                {errors.name && (
                  <p className="text-sm text-destructive">{t(errors.name.message ?? 'validation.required')}</p>
                )}
              </div>
            </div>

            <div className="space-y-2">
              <Label htmlFor="address">{t('animalPages.sources.address')}</Label>
              <Input
                id="address"
                {...register('address')}
                placeholder={t('animalPages.sources.addressPlaceholder')}
              />
            </div>

            <div className="grid grid-cols-2 gap-4">
              <div className="space-y-2">
                <Label htmlFor="contact">{t('animalPages.sources.contact')}</Label>
                <Input
                  id="contact"
                  {...register('contact')}
                  placeholder={t('animalPages.sources.contactPlaceholder')}
                />
              </div>
              <div className="space-y-2">
                <Label htmlFor="phone">{t('animalPages.sources.phone')}</Label>
                <div className="flex gap-2">
                  <Input
                    id="phone"
                    className="flex-1"
                    {...register('phone')}
                    placeholder={t('animalPages.sources.phonePlaceholder')}
                  />
                  <div className="flex items-center gap-2 shrink-0">
                    <span className="text-muted-foreground">#</span>
                    <Input
                      className="w-24"
                      placeholder={t('animalPages.sources.extPlaceholder')}
                      {...register('phone_ext')}
                    />
                  </div>
                </div>
              </div>
            </div>

            <div className="grid grid-cols-2 gap-4">
              <div className="space-y-2">
                <Label htmlFor="sort_order">{t('animalPages.sources.sortOrder')}</Label>
                <Input
                  id="sort_order"
                  type="number"
                  {...register('sort_order', { valueAsNumber: true })}
                />
              </div>
              {editingSource && (
                <div className="space-y-2">
                  <Label>{t('animals.status')}</Label>
                  <div className="flex items-center gap-4 pt-2">
                    <label className="flex items-center gap-2 cursor-pointer">
                      <input
                        type="radio"
                        name="is_active_radio"
                        checked={isActiveValue}
                        onChange={() => setValue('is_active', true)}
                        className="w-4 h-4 text-primary"
                      />
                      <span className="text-sm">{t('animalPages.sources.active')}</span>
                    </label>
                    <label className="flex items-center gap-2 cursor-pointer">
                      <input
                        type="radio"
                        name="is_active_radio"
                        checked={!isActiveValue}
                        onChange={() => setValue('is_active', false)}
                        className="w-4 h-4 text-primary"
                      />
                      <span className="text-sm">{t('animalPages.sources.inactive')}</span>
                    </label>
                  </div>
                </div>
              )}
            </div>

            <DialogFooter>
              <Button type="button" variant="outline" onClick={handleCloseDialog}>
                {t('common.cancel')}
              </Button>
              <Button
                type="submit"
                disabled={createMutation.isPending || updateMutation.isPending}
                className="bg-primary hover:bg-primary/90"
              >
                {(createMutation.isPending || updateMutation.isPending) && (
                  <Loader2 className="h-4 w-4 mr-2 animate-spin" />
                )}
                {editingSource ? t('common.update') : t('common.create')}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
      <ConfirmDialog state={dialogState} />
    </div>
  )
}
