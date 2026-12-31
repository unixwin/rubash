x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (( $# == 0 )) && {
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        :
        v=$(
          x+=z
          printf '<%s>\n' "97:$x:$v" >&2
          (( n % 2 ))
        )
        echo "sub:$?:$v"
        if [[ $x = b* ]]; then continue; fi
      done
    } || echo "fallback:$?"
    return 3
  }
  ! inner b
  echo "fn:$?:$x"
}
outer bx
