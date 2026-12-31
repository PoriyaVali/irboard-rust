/** The curve through the approved plans that tailored packages are priced by. */
export interface PackageModel {
    base_usd: number;
    offset_gb: number;
    reference_gb: number;
    reference_days: number;
    alpha: number;
    beta: number;
}

/** What a package costs before discounts, as the server works it out: down to a full thousand. */
export const packagePrice = (model: PackageModel, rate: number, gb: number, days: number) => {
    const volume = ((gb + model.offset_gb) / model.reference_gb) ** model.alpha;
    const time = (days / model.reference_days) ** model.beta;
    return Math.floor((model.base_usd * volume * time * rate) / 1000) * 1000;
};
