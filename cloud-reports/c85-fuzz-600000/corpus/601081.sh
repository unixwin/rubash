x=ax
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        x+=a
        v=$(
          case "$x" in
            a*|b*)
              x+=z
              printf '%s\0' "82:$x:$1:$#" >&2
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        )
        echo "sub:$?:$v"
        if [[ $x = b* ]]; then continue 2; fi
      done
    done
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer ab "$x"
trap - DEBUG
