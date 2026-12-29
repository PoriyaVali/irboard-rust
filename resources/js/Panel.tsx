import { Head, Link } from '@inertiajs/react';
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

export function Brand() {
    return (
        <span className="brand">
            <img src="/favicon.svg" width="40" height="40" alt="" />
            ایربورد
        </span>
    );
}

export function Panel({ title, children }: { title: string; children: ReactNode }) {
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
                    <Link href="/logout" method="post" as="button" className="quiet">
                        خروج از حساب
                    </Link>
                </nav>
            </header>
            <main className="panel">{children}</main>
        </>
    );
}
