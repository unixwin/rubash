shopt -s extglob
shopt -s nocasematch
for v in ice ICE Frosty sun ''
do
    case $v in
        !(ice|frost*)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
