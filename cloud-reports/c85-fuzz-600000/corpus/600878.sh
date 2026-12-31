x=a
if [[ $x = a* ]]; then
  (
    (
      case "$x" in
        [ab]*)
          {
            read -r v
            trap 'echo "ERR:$?:$x"' ERR
            for ((i=1;i<=2;i++)); do
              :
              printf '<%s>\n' "75:$x:$v"
              echo "err:$x" >&2
              if [[ $x = b* ]]; then continue; fi
            done
            trap - ERR
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
