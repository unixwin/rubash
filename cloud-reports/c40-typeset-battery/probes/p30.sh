# Print an exported readonly function name and its flags
wave() { echo hi; }
declare -frx wave
declare -Fp wave
