shopt -s extglob
for v in al ex '@(al|ex)'
do
    case $v in
        "@(al|ex)") printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
