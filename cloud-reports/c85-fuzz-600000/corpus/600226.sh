x=ab
! false && {
  case "$x$i" in
    a*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        echo "iter:$?:$i"
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s\0' "97:$x:$v" >&2
            :
            return 3
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer a b
        if [[ $x = b* ]]; then break; fi
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
