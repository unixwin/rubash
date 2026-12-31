set -e
for i in {1..12000}; do
    declare -A items=([a]=zero [b]=one [c]=two [d]=three [e]=four [f]=five [g]=six [h]="$i")
done
[[ ${#items[@]} == 8 && ${items[a]} == zero && ${items[h]} == 12000 ]]
