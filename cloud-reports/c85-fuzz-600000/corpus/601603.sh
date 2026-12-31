x=b
case "$x" in
  a*|b*)
    (
      set -m
      (
        set -o pipefail
        {
          if ! false; then
            (( n+=1 ))
            printf '<%s>\n' "66:$x"
            false
          else
            echo "no:$x"
          fi
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
