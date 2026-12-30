import { Head, Link, usePage } from '@inertiajs/react';
import type { ReactNode } from 'react';

export interface Ticket {
    id: number;
    subject: string;
    user_id: number;
    level: number;
    closed: boolean;
}
export const priority = ['کم', 'عادی', 'فوری'];
export const number = (id: number) => id.toLocaleString('fa-IR', { useGrouping: false });
export const money = (n: number, symbol = 'تومان') => n.toLocaleString('fa-IR') + ' ' + symbol;
export const formatBytes = (bytes: number) => {
    if (!bytes || bytes <= 0) return '۰ بایت';
    const gib = bytes / 1073741824;
    if (gib >= 1) return gib.toLocaleString('fa-IR', { maximumFractionDigits: 2 }) + ' GiB';
    const mib = bytes / 1048576;
    if (mib >= 1) return mib.toLocaleString('fa-IR', { maximumFractionDigits: 1 }) + ' MiB';
    return bytes.toLocaleString('fa-IR') + ' بایت';
};

interface SharedProps {
    status?: string | null;
    nav_admin?: boolean;
    nav_staff?: boolean;
    admin_base_path?: string;
    currency_symbol?: string;
    [key: string]: unknown;
}

export function useCurrency(): string {
    const { props } = usePage<SharedProps>();
    return typeof props.currency_symbol === 'string' && props.currency_symbol ? props.currency_symbol : 'تومان';
}

export function useAdminBasePath(): string {
    const { props } = usePage<SharedProps>();
    return typeof props.admin_base_path === 'string' && props.admin_base_path ? props.admin_base_path : '/admin';
}

export function Brand() {
    return (
        <span className="brand">
            <img src="/favicon.svg" width="40" height="40" alt="" />
            ایربورد
        </span>
    );
}

export function Panel({ title, children }: { title: string; children: ReactNode }) {
    const { props } = usePage<SharedProps>();
    const isAdmin = Boolean(props.nav_admin);
    const isStaff = Boolean(props.nav_staff) || isAdmin;
    const adminBasePath =
        typeof props.admin_base_path === 'string' && props.admin_base_path ? props.admin_base_path : '/admin';
    const status = typeof props.status === 'string' && props.status ? props.status : null;

    return (
        <>
            <Head title={title} />
            <header>
                <nav>
                    <Link href="/dashboard">
                        <Brand />
                    </Link>
                    <Link href="/dashboard">پشتیبانی</Link>
                    <Link href="/shop">اشتراک و کیف پول</Link>
                    <Link href="/store">فروشگاه و رسانه</Link>
                    <Link href="/invites">دعوت و وفاداری</Link>
                    <Link href="/account">حساب و آموزش</Link>
                    {isStaff && <Link href="/reseller">نمایندگی</Link>}
                    {isAdmin && <Link href={adminBasePath}>مدیریت کل</Link>}
                    <Link href="/logout" method="post" as="button" className="quiet">
                        خروج از حساب
                    </Link>
                </nav>
            </header>
            <main className="panel">
                {status && (
                    <div className="flash" role="status">
                        {status}
                    </div>
                )}
                {children}
            </main>
        </>
    );
}
