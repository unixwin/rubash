x=ax
case "$x" in
  a*)
    {
      if [[ $x = a* ]]; then
        (
          set -m
          (
            x+=z
            printf '<%s>\n' "46:$x:$1:$#"
            (( n % 2 ))
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
