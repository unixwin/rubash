x=b
set -o pipefail
{
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    (
      set -m
      (
        case "$x$1" in
          a*|b*)
            printf '%s\0' "43:$x"
            (( n % 2 ))
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
