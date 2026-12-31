x=a
(
  set -m
  (
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      [[ $x = a* ]] && {
        case "$x" in
          a*)
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            {
              read -r v
              (( n+=1 ))
              printf '%s\n' "9:$x:$v"
              echo "err:$x" >&2
            } 2>out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            trap - DEBUG
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } || echo "fallback:$?"
      if [[ $x = b* ]]; then break; fi
    done
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
