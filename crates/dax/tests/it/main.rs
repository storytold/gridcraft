//! The dax crate's integration tests: one binary for every suite.

// Each file is one suite; module names keep their helpers separate.

mod aggregation;
mod binder;
mod catalog;
mod coverage;
mod data_types;
mod eval_audit_dispatch;
mod eval_audit_semantics;
mod eval_storage_differential;
mod eval_storage_fallback;
mod eval_storage_scale;
mod eval_storage_wiring;
mod evaluator;
mod functions_date_time;
mod functions_filter;
mod functions_financial;
mod functions_information;
mod functions_logical;
mod functions_math_trig;
mod functions_other;
mod functions_parent_child;
mod functions_relationships;
mod functions_statistical;
mod functions_table_manipulation;
mod functions_text;
mod functions_time_intelligence;
mod functions_visual_calculations;
mod model_file_vertipaq_read;
mod model_file_vertipaq_valuews;
mod model_file_vertipaq_write;
mod model_file_vertipaq_xpress;
mod pivot_related_errors;
mod pivot_related_snowflake;
mod pivot_related_star;
mod pivot_table;
mod statements;
mod storage;
mod storage_compression_encoding;
mod storage_compression_footprint;
mod storage_integrity_cycles;
mod storage_integrity_report;
