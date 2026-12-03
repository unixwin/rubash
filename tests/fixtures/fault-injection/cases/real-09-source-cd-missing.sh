# arm: real
# about: source and cd against missing operands
# gnu-source: builtins/source.def source_builtin -> evalfile.c _evalfile file_error; builtins/cd.def cd_builtin
. ./missing.sh; echo "source=$?"
cd ./missing_dir; echo "cd=$?"
