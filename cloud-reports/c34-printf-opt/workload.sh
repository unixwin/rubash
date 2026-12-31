# Run as SHELL workload.sh CASE ITERATIONS. No external commands in the loops.
# Choose the loop once. The parent supplies the stdout sink and the time zone.
shape=$1
n=$2
case $shape in
    noop)       for ((i=0; i<n; i++)); do : '%s' 123456; done ;;
    string)     for ((i=0; i<n; i++)); do printf '%s' 123456; done ;;
    decimal)    for ((i=0; i<n; i++)); do printf '%d' 123456; done ;;
    hex)        for ((i=0; i<n; i++)); do printf '%x' 123456; done ;;
    quote)      for ((i=0; i<n; i++)); do printf '%q' 'a b*$'; done ;;
    width)      for ((i=0; i<n; i++)); do printf '%12.4s' 123456; done ;;
    stars)      for ((i=0; i<n; i++)); do printf '%*.*s' 12 4 123456; done ;;
    negative)   for ((i=0; i<n; i++)); do printf '%d' -123456; done ;;
    zero)       for ((i=0; i<n; i++)); do printf '%010d' 123456; done ;;
    negzero)    for ((i=0; i<n; i++)); do printf '%010d' -123456; done ;;
    argv|reuse|lines)
        set -- {100000..100255}
        case $shape in
            argv)  for ((i=0; i<n; i++)); do : '%s,' "$@"; done ;;
            reuse) for ((i=0; i<n; i++)); do printf '%s,' "$@"; done ;;
            lines) for ((i=0; i<n; i++)); do printf '%s\n' "$@"; done ;;
        esac ;;
    date)
        for ((i=0; i<n; i++)); do printf '%(%Y-%m-%dT%H:%M:%S)T' 1700000000; done ;;
    dates|dates-empty)
        set -- {1700000000..1700000063}
        for ((i=0; i<n; i++)); do printf '%(%Y-%m-%dT%H:%M:%S)T' "$@"; done ;;
    scalar)
        for ((i=0; i<n; i++)); do printf -v out '%d' "$i"; done
        printf '%s\n' "$out" ;;
    index8|index256)
        case $shape in
            index8)   a=({0..7}) ;;
            index256) a=({0..255}) ;;
        esac
        for ((i=0; i<n; i++)); do printf -v 'a[7]' '%d' "$i"; done
        printf '%s %s %s\n' "${#a[@]}" "${a[0]}" "${a[7]}" ;;
    assoc)
        declare -A a=([key]=old [other]=keep)
        for ((i=0; i<n; i++)); do printf -v 'a[key]' '%d' "$i"; done
        printf '%s %s %s\n' "${#a[@]}" "${a[other]}" "${a[key]}" ;;
    *) exit 2 ;;
esac
# Also make a missing or prematurely exited loop detectable in the dry run.
printf '#%s\n' "$i"
