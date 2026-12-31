x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x$1" in
      a|b?)
        (( $# == 0 )) && {
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              :
              (( n+=1 ))
              printf '%s\n' "53:$?:$x"
              [[ $x = a* ]]
              if [[ $x = b* ]]; then break 2; fi
            done
          done
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
