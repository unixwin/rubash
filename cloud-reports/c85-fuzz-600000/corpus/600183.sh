x=b
(
  (
    set -o pipefail
    {
      set -E
      trap 'echo "ERR:$?:$x" >&2' ERR
      case "$x" in
        a*)
          {
            i=0
            while (( i < 2 )); do
              (( ++i ))
              :
              printf '<%s>\n' "79:$x:$i:$j"
              [[ $x = a* ]]
              if [[ $x = b* ]]; then continue; fi
            done
          } &>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
