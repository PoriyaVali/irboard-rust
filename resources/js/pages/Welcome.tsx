import { Head } from '@inertiajs/react';

import { useState } from 'react';

interface Props {
    name: string;
    laravelVersion: string;
}

export default function Welcome({ name, laravelVersion }: Props) {
    const [status, setStatus] = useState('');
    async function checkHealth() {
        setStatus('در حال بررسی…');
        try {
            const result = await fetch('/up', { cache: 'no-store', signal: AbortSignal.timeout(5000) });
            setStatus(result.ok ? 'سرور در دسترس است.' : 'سرور خطا برگرداند.');
        } catch {
            setStatus('ارتباط با سرور برقرار نشد.');
        }
    }

    return (
        <>
            <Head title={name} />
            <main className="grid min-h-dvh place-items-center bg-[#f3f6ef] px-6 text-[#103732]">
                <section className="w-full max-w-md">
                    <div className="flex items-center gap-3">
                        <img src="/favicon.svg" width="48" height="48" alt="" />
                        <h1 className="text-3xl font-bold">ایربورد</h1>
                    </div>
                    <p className="mt-8 text-lg leading-9">نسخهٔ جدید پنل در حال ساخت است.</p>
                    <footer className="mt-8 flex flex-wrap items-center justify-between gap-4 border-t border-[#103732]/15 pt-5 text-sm">
                        <button
                            type="button"
                            className="cursor-pointer underline underline-offset-4"
                            onClick={() => void checkHealth()}
                        >
                            بررسی سلامت سرور
                        </button>
                        <span dir="ltr" className="font-mono text-xs">
                            Laravel for Rust {laravelVersion}
                        </span>
                    </footer>
                    <p role="status" className="mt-3 min-h-6 text-sm">
                        {status}
                    </p>
                </section>
            </main>
        </>
    );
}
