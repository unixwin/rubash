# List a reference even though it forms part of a cycle
declare -n end=start start=end
declare -p start end
