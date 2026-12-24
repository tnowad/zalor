# Product catalogs (zBusiness)

**Nothing here was captured on the wire.** Read from the Zalo PC renderer bundle
(`compact-app-pc.6e40982504e66f1664fe.js`, byte offsets as `PC@<offset>`).

All calls are `POST {catalog}/api/prodcatalog/...` with `params=<AES>` in the body (PC@15643527 on).

| Call | cmd | Params | Where |
|---|---|---|---|
| `catalog/create` | 12073 | `catalog_name, catalog_photo: ""` | PC@17368926 |
| `catalog/update` | 12078 | `catalog_id, catalog_name, catalog_photo` (the first product's photo) | PC@17380240 |
| `catalog/delete` | 12079 | `catalog_id` | PC@17368926 |
| `product/create` | 12040 | `create_time, product_name, price` (digits or `""`), `description, product_photos` (URL list), `catalog_id, currency_unit` (`"₫"`) | PC@6592974 |
| `product/update` | 12041 | the same with `product_id` | PC@6591024 |
| `product/delete` | 12042 | `product_id, catalog_id` | PC@17368655 |
| `product/mdelete` | 12127 | `product_ids` (list), `catalog_id` | PC@17368792 |

`catalog/create` answers `{item: {id, name, ...}, version_ls_catalog}` (PC@17379940).

Product photo: `POST {file}/api/product/upload/photo` (12036, PC@4925757), the chunked upload of
feature `UploadPersist` with `featureId: 2` (PC@6587192): params `totalChunk, fileName, clientId,
totalSize, imei, chunkId, featureId` (PC@4079353), no `toid` and no `type` query, chunk in
`chunkContent`. The URL (`normalUrl`) is in the answer; there is no control to wait for.

Limits from the config defaults (`product_catalog`, PC@8504456): 10 catalogs, 100 products per
catalog, 1 photo of at most 10 MB per product, catalog name 36, product name 120, description
3000, price 9 digits.

The PC has no move or duplicate. zalor does both with the calls above: a copy is a
`product/create`; a move creates the copy first and deletes the original only after it succeeded.

Not done: `catalog/register` (switching the feature on for an account; 12031), `product/view`.
