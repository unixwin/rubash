x=by
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if (( i == 2 )); then continue; fi
      {
        read -r v
        case "$x" in
          a|b?)
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            (( $# == 0 )) && {
              (( n+=1 ))
              printf '<%s>\n' "32:$x:$1:$#" >&2
              (( n % 2 ))
            } || echo "fallback:$?"
            trap - ERR
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      echo "iter:$?:$i"
    done
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
