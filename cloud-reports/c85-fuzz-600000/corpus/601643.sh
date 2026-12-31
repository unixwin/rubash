x=a
(
  set -m
  (
    case "$x$1" in
      a*)
        set -o pipefail
        {
          for ((i=1;i<=2;i++)); do
            :
            printf '%s\n' "24:$x:$i:$j"
            (( n % 2 ))
            if [[ $x = b* ]]; then break; fi
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
