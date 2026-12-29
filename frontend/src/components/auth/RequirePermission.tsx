import { Navigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { useAuthHasPermission, useAuthHasRole, useAuthIsAdmin, useAuthIsGuest, useAuthStore } from '@/stores/auth'
import { isAdminRole } from '@/lib/authRoles'
import { AlertTriangle, Loader2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { useGoBack } from '@/hooks/useGoBack'

interface RequirePermissionProps {
    children: React.ReactNode
    /** 需要的權限代碼 */
    permission?: string
    /** 需要的角色 */
    role?: string
    /** 任一符合即可的權限或角色列表 */
    anyOf?: { permission?: string; role?: string }[]
    /** 無權限時的行為：redirect 導向首頁，message 顯示提示 */
    fallback?: 'redirect' | 'message'
    /** 自定義導向路徑 */
    redirectTo?: string
    /** Guest 也走正常權限檢查（預設 guest 全通行） */
    guestBlock?: boolean
}

/**
 * 權限保護組件
 * 用於在頁面級別檢查使用者是否有權限訪問
 */
export function RequirePermission({
    children,
    permission,
    role,
    anyOf,
    fallback = 'message',
    redirectTo = '/dashboard',
    guestBlock = false,
}: RequirePermissionProps) {
    const { t } = useTranslation()
    const goBack = useGoBack('/')
    const hasPermission = useAuthHasPermission()
    const hasRole = useAuthHasRole()
    const isAdmin = useAuthIsAdmin()
    const isGuest = useAuthIsGuest()
    // auth 尚未初始化（checkAuth /me 尚未回來）時，權限清單可能還沒載入。
    // 此時先顯示載入中，避免在權限就緒前誤判「無權限」而卡住（尤其模擬登入 reload 後）。
    const isInitialized = useAuthStore((s) => s.isInitialized)

    const matchesRole = (requiredRole: string) =>
        isAdminRole(requiredRole) ? isAdmin : hasRole(requiredRole)

    // 檢查權限
    const checkAccess = (): boolean => {
        // Guest 預設全通行；guestBlock 時走正常權限檢查
        if (isGuest && !guestBlock) return true

        // 如果指定了 anyOf，只要任一符合即可
        if (anyOf && anyOf.length > 0) {
            return anyOf.some(item => {
                if (item.permission && hasPermission(item.permission)) return true
                if (item.role && matchesRole(item.role)) return true
                return false
            })
        }

        // 檢查單一權限
        if (permission && hasPermission(permission)) return true
        // 檢查單一角色
        if (role && matchesRole(role)) return true
        // 如果沒有指定任何條件，預設有權限
        if (!permission && !role && (!anyOf || anyOf.length === 0)) return true

        return false
    }

    // 權限資料尚未就緒 → 顯示載入中而非提早判定無權限
    if (!isInitialized) {
        return (
            <div className="container mx-auto py-12 flex items-center justify-center">
                <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
            </div>
        )
    }

    const hasAccess = checkAccess()

    if (!hasAccess) {
        if (fallback === 'redirect') {
            return <Navigate to={redirectTo} replace />
        }

        // 顯示無權限訊息
        return (
            <div className="container mx-auto py-12 flex items-center justify-center">
                <Card className="max-w-md">
                    <CardHeader className="text-center">
                        <div className="mx-auto mb-4 w-16 h-16 rounded-full bg-status-warning-bg flex items-center justify-center">
                            <AlertTriangle className="h-8 w-8 text-status-warning-text" />
                        </div>
                        <CardTitle>{t('auth.permission.noAccessTitle')}</CardTitle>
                        <CardDescription>
                            {t('auth.permission.noAccessDescription')}
                        </CardDescription>
                    </CardHeader>
                    <CardContent className="text-center">
                        <Button
                            variant="outline"
                            onClick={goBack}
                        >
                            {t('notFound.goBack')}
                        </Button>
                    </CardContent>
                </Card>
            </div>
        )
    }

    return <>{children}</>
}

export default RequirePermission
