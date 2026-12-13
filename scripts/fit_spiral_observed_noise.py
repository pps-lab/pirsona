#!/usr/bin/env python3
"""Fit a centered Gaussian convolved with half-unit uniform rounding noise.

The output extrapolates coefficient tails and applies Spiral's coefficient
union bound. Histogram coefficients within a response can be correlated.
"""
import argparse
import csv
import math
from pathlib import Path

LOG_TWO = math.log(2.0)
LOG_TWO_PI = math.log(2.0 * math.pi)


def log_one_minus_exp(value):
    if value >= 0.0:
        return -math.inf
    if value > -LOG_TWO:
        return math.log(-math.expm1(value))
    return math.log1p(-math.exp(value))


def log_integrated_normal_tail(value):
    # H(t) = phi(t) - t * P(N(0,1)>t). The expansion avoids cancellation.
    if value > 8.0:
        term = total = 1.0
        for index in range(1, 12):
            term *= -(2 * index + 1) / (value * value)
            total += term
        return -value * value / 2.0 - LOG_TWO_PI / 2.0 - 2.0 * math.log(value) + math.log(total)
    density = math.exp(-value * value / 2.0) / math.sqrt(2.0 * math.pi)
    tail = math.erfc(value / math.sqrt(2.0)) / 2.0
    return math.log(density - value * tail)


def log_absolute_tail(threshold, sigma):
    # P(|G+U| >= x), G~N(0,sigma^2), U~Uniform[-1/2,1/2].
    if threshold == math.inf:
        return -math.inf
    lower = log_integrated_normal_tail((threshold - 0.5) / sigma)
    upper = log_integrated_normal_tail((threshold + 0.5) / sigma)
    return min(0.0, LOG_TWO + math.log(sigma) + lower + log_one_minus_exp(upper - lower))


def log_gaussian_absolute_tail(threshold, sigma):
    value = threshold / sigma
    if value < 8.0:
        return math.log(math.erfc(value / math.sqrt(2.0)))
    term = total = 1.0
    for index in range(1, 12):
        term *= -(2 * index - 1) / (value * value)
        total += term
    return LOG_TWO - value * value / 2.0 - LOG_TWO_PI / 2.0 - math.log(value) + math.log(total)


def fit(histogram):
    populated = [(a, b, n) for a, b, n in histogram if n]

    def loss(log_sigma):
        sigma = math.exp(log_sigma)
        result = 0.0
        for lower, upper, count in populated:
            left = log_absolute_tail(lower, sigma)
            right = log_absolute_tail(upper, sigma)
            mass = left + log_one_minus_exp(right - left)
            if not math.isfinite(mass):
                return math.inf
            result -= count * mass
        return result

    grid = [math.log(1e-5) + index * math.log(4.0 / 1e-5) / 80.0 for index in range(81)]
    best = min(range(len(grid)), key=lambda i: loss(grid[i]))
    assert best not in (0, len(grid) - 1), "Fit reached search boundary"
    lower, upper = grid[best - 1], grid[best + 1]
    ratio = (math.sqrt(5.0) - 1.0) / 2.0
    left, right = upper - ratio * (upper - lower), lower + ratio * (upper - lower)
    left_loss, right_loss = loss(left), loss(right)
    for _ in range(60):
        if left_loss < right_loss:
            upper, right, right_loss = right, left, left_loss
            left = upper - ratio * (upper - lower)
            left_loss = loss(left)
        else:
            lower, left, left_loss = left, right, right_loss
            right = lower + ratio * (upper - lower)
            right_loss = loss(right)
    return math.exp((lower + upper) / 2.0)


def fit_component(histogram):
    count = sum(n for _, _, n in histogram)
    sigma = fit(histogram)
    tail_sigma = sigma
    for threshold in (0.5, 0.52, 0.55, 0.6, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0):
        exceedances = sum(n for a, _, n in histogram if a >= threshold - 1e-12)
        if exceedances < 20:
            continue
        observed = math.log(exceedances / count)
        lower, upper = tail_sigma, 16.0
        if log_absolute_tail(threshold, lower) >= observed:
            continue
        for _ in range(60):
            middle = (lower + upper) / 2.0
            if log_absolute_tail(threshold, middle) < observed:
                lower = middle
            else:
                upper = middle
        tail_sigma = upper
    cumulative = 0
    cdf_distance = 0.0
    for _, upper, n in histogram:
        cumulative += n
        fitted_cdf = -math.expm1(log_absolute_tail(upper, sigma))
        cdf_distance = max(cdf_distance, abs(cumulative / count - fitted_cdf))
    overflow = any(n and not math.isfinite(b) for _, b, n in histogram)
    total_sigma = math.inf if overflow else math.sqrt(
        sum(n * ((a + b) / 2.0) ** 2 for a, b, n in histogram if n) / count)
    return dict(coefficients=count, sigma_q1=sigma, total_noise_sigma_q1=total_sigma,
                gaussian_width_q1=sigma * math.sqrt(2 * math.pi),
                tail_calibrated_sigma_q1=tail_sigma, cdf_max_distance=cdf_distance)


def log_sum(values):
    largest = max(values)
    return largest + math.log(sum(math.exp(value - largest) for value in values))


def write_csv(path, rows):
    with path.open("w", newline="") as destination:
        writer = csv.DictWriter(destination, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def summarize(directory, output, validation_path=None, expected_groups=14):
    validation = {}
    if validation_path is not None:
        with validation_path.open() as source:
            validation = {(r["height"], r["role"], r["workload"]): r for r in csv.DictReader(source)}
    summary = []
    components = []
    for path in sorted(directory.glob("*.hist.csv")):
        height, role, workload = path.name.removesuffix(".hist.csv").split("-")
        histograms = {}
        with path.open() as source:
            for row in csv.DictReader(source):
                histograms.setdefault(int(row["entry"]), []).append(
                    (float(row["lower"]), float(row["upper"]), int(row["count"])))
        with path.with_name(path.name.replace(".hist.csv", ".trials.csv")).open() as source:
            trials = list(csv.DictReader(source))
        assert len(trials) == 20
        fitted = []
        shared_role = "tree+kpir" if role in ("tree", "kpir") and int(height) in (20, 26, 28) else role
        for entry, histogram in histograms.items():
            component = fit_component(histogram)
            per_response = component["coefficients"] // len(trials)
            assert component["coefficients"] == per_response * len(trials)
            component["fitted_query_union_log2"] = min(0.0, (math.log(per_response) + log_absolute_tail(2.0, component["sigma_q1"])) / LOG_TWO)
            component["tail_calibrated_query_union_log2"] = min(0.0, (math.log(per_response) + log_absolute_tail(2.0, component["tail_calibrated_sigma_q1"])) / LOG_TWO)
            gaussian_tail = log_gaussian_absolute_tail(2.0, component["total_noise_sigma_q1"])
            component["total_noise_gaussian_query_log2"] = min(0.0, (math.log(per_response) + gaussian_tail) / LOG_TWO)
            fitted.append(component)
            components.append(dict(height=height, role=shared_role, workload=workload,
                                   entry=entry, **component))
        def query_estimate(field):
            return min(0.0, log_sum([c[field] * LOG_TWO for c in fitted]) / LOG_TWO)
        previous = validation.get((height, shared_role, workload), {})
        validation_trials = int(previous.get("trials", 0))
        failures = int(previous.get("decoding_failures", 0)) + sum(r["decode_ok"] == "false" for r in trials)
        exceedances = int(previous.get("envelope_exceedances", 0)) + sum(r["inside_envelope"] == "false" for r in trials)
        summary.append(dict(
            height=height, role=shared_role, workload=workload, fit_trials=len(trials),
            coefficients=sum(c["coefficients"] for c in fitted),
            heuristic_query_log2=trials[0]["failure_estimate_log2"],
            validation_trials=validation_trials,
            all_observed_trials=validation_trials+len(trials),
            all_observed_failures=failures,
            all_envelope_exceedances=exceedances,
            empirical_failure_fraction=failures/(validation_trials+len(trials)),
            max_sigma_q1=max(c["sigma_q1"] for c in fitted),
            fitted_query_union_log2=query_estimate("fitted_query_union_log2"),
            total_noise_gaussian_query_log2=query_estimate("total_noise_gaussian_query_log2"),
            tail_calibrated_query_union_log2=query_estimate("tail_calibrated_query_union_log2"),
            max_cdf_distance=max(c["cdf_max_distance"] for c in fitted),
            measured_failures=sum(r["decode_ok"] == "false" for r in trials),
            model="per_polynomial_centered_gaussian_plus_uniform_rounding",
        ))
    assert len(summary) == expected_groups, f"Expected {expected_groups} workload fits, got {len(summary)}"
    write_csv(output, summary)
    write_csv(output.with_name(output.stem + "-components.csv"), components)
    for row in summary:
        print(row["height"], row["role"], row["workload"], row["max_sigma_q1"],
              row["fitted_query_union_log2"], row["tail_calibrated_query_union_log2"], row["max_cdf_distance"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--validation", type=Path)
    parser.add_argument("--expected-groups", type=int, default=14)
    args = parser.parse_args()
    summarize(args.directory, args.output, args.validation, args.expected_groups)
