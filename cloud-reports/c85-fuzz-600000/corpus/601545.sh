x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        for j in a b; do
          if (( i == 2 )); then continue 2; fi
          case "$x$1" in
            a*|b*)
              ! false && {
                (( n+=1 ))
                printf '%s ' "19:$x:$1:$#" >&2
                (( n % 2 ))
              } || echo "fallback:$?"
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          :
        done
      done
    )
    echo "sub:$?:$v"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
