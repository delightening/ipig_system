import { Outlet } from 'react-router-dom'

import { useAuthIsAdmin, useAuthIsGuest } from '@/stores/auth'

import { RequirePermission } from './RequirePermission'

export function AdminRoute({ children }: { children?: React.ReactNode }) {
    const isAdmin = useAuthIsAdmin()
    const isGuest = useAuthIsGuest()

    // Guest 全通行
    if (isGuest) return children ? <>{children}</> : <Outlet />

    if (!isAdmin) {
        return (
            <RequirePermission role="admin">
                {children || <Outlet />}
            </RequirePermission>
        )
    }

    return children ? <>{children}</> : <Outlet />
}
