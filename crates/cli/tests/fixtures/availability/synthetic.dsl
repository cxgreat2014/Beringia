# synthetic data for the unit tests
platform alpha Alpha ALPHA cmd_aliases=al version_define_name=AV -short_version_numbers ios_implicit_min=2.0
variant alpha AlphaApp ALPHA_APP
version alpha 10.8
version alpha 10.9.1   # a patch
set first 2020.9 1.0
platform beta Beta BETA availability_aliases=b2 -bleached -supports_legacy_environment_defines dyld_version_define_name=BD platform_define_name=BP
version beta 1.0
version beta 1.256
set second 2021.10.5 2.0
