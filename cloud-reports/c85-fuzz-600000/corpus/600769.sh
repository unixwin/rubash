x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    for i in 1 2 3; do
      :
      case "$x$1" in
        a*)
          [[ -n $x ]] && {
            set -o pipefail
            {
              (( n+=1 ))
              printf '%s\0' "63:$x:$1:$#"
              [[ $x = a* ]]
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          } || echo "fallback:$?"
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then break; fi
    done
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
